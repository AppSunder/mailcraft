// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask web-manifest <folder> --version <X.Y.Z> [--check]`: `manifest.json` for the browser build (#1525).
//!
//! `{"files": {"<path>": "<sha256>", …}, "version": "…"}` (keys in that order): every file under the folder except
//! `manifest.json` itself, by `/`-separated path relative to the folder, sorted by path. Written
//! as indented JSON with a final newline, so the same files always give the same bytes. `--check`
//! writes nothing and fails on any file the manifest doesn't list, any it lists that is missing,
//! any whose hash differs, and on a manifest that isn't exactly what `write` would make. Prints
//! the manifest's own SHA-256 (the line in the release notes).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const NAME: &str = "manifest.json";

/// `cargo xtask web-externalise <folder>`: the page trunk writes starts the app from an inline
/// `<script type="module">`, which the site's Content-Security-Policy (`script-src 'self'`) refuses.
/// Move it into `init-<hash>.js` beside the page and point the page at it. Fails when the page
/// still has any inline script, `<style>` or `style=` afterwards (or no start script at all).
pub fn externalise(args: &[&str]) -> Result<(), String> {
    let [dir] = args else { return Err("usage: cargo xtask web-externalise <folder>".into()) };
    let page = Path::new(dir).join("index.html");
    let html = fs::read_to_string(&page).map_err(|e| format!("{}: {e}", page.display()))?;
    let open = "<script type=\"module\">";
    let (start, end) = html
        .find(open)
        .and_then(|s| html.get(s..).and_then(|t| t.find("</script>")).map(|e| (s, s + e)))
        .ok_or("index.html has no inline module script to move")?;
    let code = html.get(start + open.len()..end).unwrap_or_default();
    let name = format!("init-{}.js", &hex(ring::digest::digest(&ring::digest::SHA256, code.as_bytes()).as_ref())[..16]);
    fs::write(Path::new(dir).join(&name), code.trim_start_matches('\n')).map_err(|e| format!("{name}: {e}"))?;
    let page_text = format!("{}<script type=\"module\" src=\"./{name}\"></script>{}", &html[..start], &html[end + "</script>".len()..]);
    for bad in ["<style", " style="] {
        if page_text.contains(bad) {
            return Err(format!("index.html still has `{bad}`: the Content-Security-Policy refuses it"));
        }
    }
    if page_text.split("<script").skip(1).any(|t| !t.split('>').next().unwrap_or_default().contains("src=")) {
        return Err("index.html still has an inline script".into());
    }
    fs::write(&page, page_text).map_err(|e| format!("{}: {e}", page.display()))
}

pub fn run(args: &[&str]) -> Result<(), String> {
    const USAGE: &str = "usage: cargo xtask web-manifest <folder> --version <X.Y.Z> [--check]";
    let check = args.contains(&"--check");
    let (dir, version) = match args.iter().filter(|a| **a != "--check").collect::<Vec<_>>()[..] {
        [dir, &"--version", version] => (Path::new(dir), *version),
        _ => return Err(USAGE.into()),
    };
    crate::version::validate(version)?;
    let text = manifest(dir, version)?;
    let path = dir.join(NAME);
    if check {
        let have = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if have != text {
            return Err(format!("{NAME} doesn't match the files in {}:\n{}", dir.display(), difference(&have, &text)));
        }
    } else {
        fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    println!("{}  {NAME}", hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref()));
    Ok(())
}

/// The manifest's text for the files under `dir`.
pub fn manifest(dir: &Path, version: &str) -> Result<String, String> {
    let mut files = BTreeMap::new();
    walk(dir, "", &mut files)?;
    files.remove(NAME);
    let json = serde_json::json!({ "version": version, "files": files });
    let mut text = serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().into_string().map_err(|n| format!("file name {n:?} isn't UTF-8"))?;
        let path = format!("{prefix}{name}");
        let kind = entry.file_type().map_err(|e| format!("{path}: {e}"))?;
        if kind.is_dir() {
            walk(&entry.path(), &format!("{path}/"), out)?;
        } else if kind.is_file() {
            let bytes = fs::read(entry.path()).map_err(|e| format!("{path}: {e}"))?;
            out.insert(path, hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref()));
        } else {
            return Err(format!("{path} isn't a plain file or folder (a link?)"));
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Which files differ between the manifest on disk and the one the files give.
fn difference(have: &str, want: &str) -> String {
    let files = |text: &str| -> BTreeMap<String, String> {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| v.get("files").and_then(|f| f.as_object()).cloned())
            .map(|m| m.into_iter().map(|(k, v)| (k, v.as_str().unwrap_or_default().to_string())).collect())
            .unwrap_or_default()
    };
    let (have, want) = (files(have), files(want));
    let mut lines = Vec::new();
    for (path, hash) in &want {
        match have.get(path) {
            None => lines.push(format!("  not listed: {path}")),
            Some(h) if h != hash => lines.push(format!("  changed: {path}")),
            _ => {}
        }
    }
    lines.extend(have.keys().filter(|p| !want.contains_key(*p)).map(|p| format!("  missing: {p}")));
    if lines.is_empty() {
        lines.push("  (the files agree; the version or the layout of the manifest differs)".into());
    }
    lines.join("\n")
}

#[cfg(test)]
#[path = "web_manifest_tests.rs"]
mod web_manifest_tests;
