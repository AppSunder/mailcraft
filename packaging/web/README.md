# Hosting MailCraft for the web

`mailcraft-web-<version>.tar.gz` (from the GitHub release, or `packaging/web/package.sh`) holds a
static site in `mailcraft-web-<version>/`:

| File | What it is |
|---|---|
| `index.html` | The page. It loads everything through relative URLs. |
| `mailcraft-web-<hash>.js` | wasm-bindgen glue (generated, ES module) |
| `mailcraft-web-<hash>_bg.wasm` | The app, about 13 MB, or 5 MB with compression |
| `NotoSansGeorgian-Regular.ttf` | Georgian letters, about 35 KB; the page fetches it only when the interface language is Georgian |
| `OFL-NotoSansGeorgian.txt` | The font's licence (SIL OFL 1.1), kept beside it |
| `NOTICE` | Third-party notices, including the US English spelling dictionary |
| `LICENSE-en_US-dictionary.txt` | That dictionary's copyright notice (SCOWL `en_US`, unmodified README) |
| `style.css` hashed as `style-<hash>.css`, `init-<hash>.js` | The page's style sheet and the script that starts the app: files of their own, so the page needs no inline script or style |
| `manifest.json` | Every other file's SHA-256, sorted, and the version (see below) |
| `_headers`, `.htaccess` | Sample header rules for Netlify/Cloudflare Pages and Apache, with the Content-Security-Policy below |

There is no server-side code. Upload the folder's contents anywhere that serves static files.

## Content-Security-Policy

The page has no inline script or style, so it runs under a Content-Security-Policy. The sample
header files send

```
default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data:; connect-src 'self' https:; font-src 'self'; base-uri 'none'; form-action 'self'
```

That keeps outside scripts, styles, pictures and fonts out, and still lets the app read a JMAP
server on another origin (`connect-src https:`) and be embedded in an iframe (no `frame-ancestors`).

The build also runs under the strictest form, which nothing in it loads from another origin to
need:

```
default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data:; connect-src 'self'; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'
```

Use it when the JMAP server is on the site's own origin and nobody embeds the app. Otherwise keep
`connect-src` as wide as your servers need and `frame-ancestors` as wide as your embedders.

## Checking the files

`manifest.json` is `{"version": "…", "files": {"<path>": "<sha256>", …}}`: every file in the
folder except itself, paths relative to the folder, sorted. The release notes carry the
manifest's own SHA-256. To check a download or to sign it, see "Reproducible builds" in
[docs/releasing.md](https://github.com/UCSLabs/mailcraft/blob/main/docs/releasing.md); a host adds
its own detached signature as `manifest.json.minisig`.

A host that edits a listed file (`_headers`, `.htaccess`, `index.html`) or adds one makes the
manifest again before it signs: from a checkout of the tag, `cargo xtask web-manifest <folder>
--version <version>` rewrites `manifest.json` and prints its SHA-256, and `--check` verifies it.

`--check` refuses every file the manifest doesn't list, a `manifest.json.minisig` too: check first
and sign last, or keep the signature outside the folder while checking. Move an old signature out
before making the manifest again, or it is listed as one of the files.

## Any path works

All URLs in `index.html` are relative (`public_url = "./"` in `apps/mailcraft-web/Trunk.toml`),
so the site works at a domain root (`https://example.com/`), under a prefix
(`https://example.com/tools/mailcraft/`) and from a CDN bucket. The `.wasm`, `.js` and `.css` names carry a
content hash, so they can be cached forever. `index.html`, `NotoSansGeorgian-Regular.ttf`,
`OFL-NotoSansGeorgian.txt`, `NOTICE` and `LICENSE-en_US-dictionary.txt` have no hash and need
revalidation.

## Required server settings

- **MIME type:** serve `.wasm` as `application/wasm`. Browsers refuse to stream-compile it under
  any other type, and the app then loads slowly or not at all. Serve `.js` as `text/javascript` and `.css` as `text/css` (with `nosniff`, a style sheet sent as anything else is refused).
  Most hosts already do both. For nginx, check that `mime.types` has `application/wasm wasm;`.
- **Compression:** turn on gzip or Brotli for `.wasm`, `.js` and `.html`. That takes the
  download from about 13 MB to about 5 MB. You can also precompress (`brotli -k *.wasm`) and let
  the server send `Content-Encoding: br`.
- **Caching:** `Cache-Control: public, max-age=31536000, immutable` on the hashed `.wasm`, `.js` and
  `.css` files, and `no-cache` on `index.html`.
- **HTTPS:** WebGPU (and the clipboard) only work in a secure context, which means `https://`
  or `http://localhost`. Over plain HTTP elsewhere, the app falls back to WebGL2.
- **Opener isolation:** `Cross-Origin-Opener-Policy: same-origin` (in `_headers` and `.htaccess`)
  cuts any page this one opens off from it. MailCraft doesn't use `SharedArrayBuffer`, so it
  doesn't need `Cross-Origin-Embedder-Policy`. If your site already sends
  COEP `require-corp`, also send `Cross-Origin-Resource-Policy: same-origin` (or `cross-origin`
  when the files live on a CDN) on the app's files.

nginx example:

```nginx
location /mailcraft/ {
    # `types` replaces nginx's table: every kind of file in the folder needs its line.
    types { application/wasm wasm; text/javascript js; text/html html; text/css css; font/ttf ttf;
            application/json json; image/png png; text/plain txt; }
    gzip on;
    gzip_types application/wasm text/javascript text/html text/css application/json text/plain;
    location ~* \.(wasm|js|css)$ { add_header Cache-Control "public, max-age=31536000, immutable"; }
    location ~* index\.html$ { add_header Cache-Control "no-cache"; }
}
```

Local test: `python3 -m http.server 8765` inside the folder, then open http://localhost:8765/.

## Embedding in a page (iframe)

```html
<iframe
  src="https://example.com/mailcraft/"
  title="MailCraft image editor"
  style="width: 100%; height: 720px; border: 0;"
  allow="fullscreen; clipboard-read; clipboard-write"
  allowfullscreen>
</iframe>
```

- The app fills the iframe and follows its size, so size the iframe and not the app.
- Keyboard shortcuts go to the iframe after the user clicks into it, as with any embedded app.
- **Cross-origin embeds** work. Preferences are kept in the iframe's `localStorage`. Browsers
  that partition or block third-party storage may forget them between visits, and the app
  then starts with defaults.
- **Sandboxed iframes** need at least
  `sandbox="allow-scripts allow-same-origin allow-downloads allow-popups"`. Without
  `allow-same-origin` there's no storage. Without `allow-downloads`, Save and Export (browser
  downloads) are blocked.
- Don't send `X-Frame-Options: DENY` or a `frame-ancestors` CSP that excludes the embedding page.
  The sample header files send no `frame-ancestors`; the strict policy above does, `'none'`.

## JMAP accounts

The browser build reads JMAP accounts
([docs/jmap.md](https://github.com/UCSLabs/mailcraft/blob/main/docs/jmap.md)). Their mail
server has to answer the site's origin (CORS: `Authorization`, `Content-Type` and `Accept` allowed
in the preflight of `GET` and `POST`, and `Retry-After` exposed), and an account names the address
of its session resource itself: a page follows no redirect, so a `/.well-known/jmap` that sends the
client on can't be used. A site that signs its users in itself can name their accounts, and hand
over their credential, with `window.mailcraftJmap`, set in a `.js` file of its own that `index.html` loads with a `<script src>` before the app's
script (the Content-Security-Policy refuses an inline script); MailCraft then never asks for it.
Editing `index.html` means making `manifest.json` again (see "Checking the files").

## Renderer selection and fallback flags

MailCraft renders with wgpu. It uses **WebGPU** when the browser has it and falls back to
**WebGL2** on its own. URL query flags override this, and they work on the iframe `src` too:

| Flag | Effect |
|---|---|
| *(none)* | WebGPU if available, otherwise WebGL2 |
| `?webgl` | Force the WebGL2 backend (useful when a WebGPU driver misbehaves) |

For example: `<iframe src="https://example.com/mailcraft/?webgl" ...>`.

A browser with neither WebGPU nor WebGL2 gets a message in place of the app.
