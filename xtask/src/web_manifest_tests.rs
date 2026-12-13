// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

fn site(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("xtask-web-manifest-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("b.txt"), "b").unwrap();
    fs::write(dir.join("a.txt"), "a").unwrap();
    fs::write(dir.join("sub/c.txt"), "c").unwrap();
    dir
}

#[test]
fn lists_every_file_sorted_without_itself() {
    let dir = site("list");
    let run = |args: &[&str]| super::run(&[args, &["--version", "1.2.3"]].concat());
    let d = dir.to_str().unwrap();
    run(&[d]).unwrap();
    let text = fs::read_to_string(dir.join(NAME)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["version"], "1.2.3");
    let keys: Vec<&String> = v["files"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["a.txt", "b.txt", "sub/c.txt"]);
    // sha256("a")
    assert_eq!(v["files"]["a.txt"], "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb");
    run(&[d, "--check"]).unwrap();
    // Again over a manifest already there: same bytes.
    run(&[d]).unwrap();
    assert_eq!(fs::read_to_string(dir.join(NAME)).unwrap(), text);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_fails_on_unlisted_missing_and_changed() {
    let dir = site("check");
    let d = dir.to_str().unwrap();
    super::run(&[d, "--version", "1.0.0"]).unwrap();
    fs::write(dir.join("extra.js"), "x").unwrap();
    assert!(super::run(&[d, "--version", "1.0.0", "--check"]).unwrap_err().contains("not listed: extra.js"));
    fs::remove_file(dir.join("extra.js")).unwrap();
    fs::write(dir.join("a.txt"), "changed").unwrap();
    assert!(super::run(&[d, "--version", "1.0.0", "--check"]).unwrap_err().contains("changed: a.txt"));
    fs::write(dir.join("a.txt"), "a").unwrap();
    fs::remove_file(dir.join("b.txt")).unwrap();
    assert!(super::run(&[d, "--version", "1.0.0", "--check"]).unwrap_err().contains("missing: b.txt"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn externalise_moves_the_start_script_and_refuses_inline_style() {
    let dir = site("ext");
    let page = dir.join("index.html");
    let d = dir.to_str().unwrap();
    fs::write(&page, "<head><script type=\"module\">\nimport init from './a.js';\n</script></head>").unwrap();
    externalise(&[d]).unwrap();
    let html = fs::read_to_string(&page).unwrap();
    assert!(html.contains("<script type=\"module\" src=\"./init-"), "{html}");
    let js = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().starts_with("init-")).unwrap();
    assert_eq!(fs::read_to_string(js.path()).unwrap(), "import init from './a.js';\n");
    fs::write(&page, "<style>a{}</style><script type=\"module\">x</script>").unwrap();
    assert!(externalise(&[d]).unwrap_err().contains("<style"));
    fs::write(&page, "<p>no script</p>").unwrap();
    assert!(externalise(&[d]).is_err());
    fs::remove_dir_all(dir).unwrap();
}

/// The page as trunk 0.21 writes it: a start script, a style sheet link, preload links.
const TRUNK_PAGE: &str = "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <link rel=\"icon\" href=\"./i-1.png\" integrity=\"sha384-x\"/>\n\n<script type=\"module\">\nimport init, * as bindings from './mailcraft-web-a.js';\nconst wasm = await init({ module_or_path: './mailcraft-web-b_bg.wasm' });\n\nwindow.wasmBindings = bindings;\n\ndispatchEvent(new CustomEvent(\"TrunkApplicationStarted\", {detail: {wasm}}));\n\n</script>\n  <link rel=\"stylesheet\" href=\"./style-c.css\" integrity=\"sha384-y\"/>\n<link rel=\"modulepreload\" href=\"./mailcraft-web-a.js\" crossorigin=\"anonymous\" integrity=\"sha384-z\"><link rel=\"preload\" href=\"./mailcraft-web-b_bg.wasm\" crossorigin=\"anonymous\" integrity=\"sha384-w\" as=\"fetch\" type=\"application/wasm\"></head>\n<body>\n  <canvas id=\"mailcraft_canvas\"></canvas>\n</body>\n</html>\n";

#[test]
fn externalises_a_trunk_shaped_page_and_keeps_its_links() {
    let dir = site("trunk");
    let page = dir.join("index.html");
    fs::write(&page, TRUNK_PAGE).unwrap();
    externalise(&[dir.to_str().unwrap()]).unwrap();
    let html = fs::read_to_string(&page).unwrap();
    assert!(!html.contains("import init"), "{html}");
    assert!(html.contains("rel=\"modulepreload\"") && html.contains("rel=\"preload\"") && html.contains("style-c.css"));
    assert_eq!(html.matches("<script").count(), 1);
    let init = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().starts_with("init-")).unwrap();
    let js = fs::read_to_string(init.path()).unwrap();
    assert!(js.starts_with("import init, * as bindings from './mailcraft-web-a.js';") && js.contains("TrunkApplicationStarted"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn externalise_refuses_a_second_inline_script_and_inline_style_attributes() {
    let dir = site("inline");
    let page = dir.join("index.html");
    let d = dir.to_str().unwrap();
    fs::write(&page, "<script type=\"module\">a</script><script>window.x = 1;</script>").unwrap();
    assert!(externalise(&[d]).unwrap_err().contains("inline script"));
    // The refused page is left as it was.
    assert!(fs::read_to_string(&page).unwrap().contains("window.x"));
    fs::write(&page, "<script type=\"module\">a</script><div style=\"color: red\"></div>").unwrap();
    assert!(externalise(&[d]).unwrap_err().contains("style="));
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_link_in_the_folder_is_refused() {
    let dir = site("link");
    std::os::unix::fs::symlink("a.txt", dir.join("alias.txt")).unwrap();
    assert!(manifest(&dir, "1.0.0").unwrap_err().contains("alias.txt"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_the_top_manifest_is_left_out_and_the_bytes_are_exact() {
    let dir = site("exact");
    fs::write(dir.join("sub/manifest.json"), "nested").unwrap();
    let text = manifest(&dir, "1.2.3").unwrap();
    let h = |s: &str| hex(ring::digest::digest(&ring::digest::SHA256, s.as_bytes()).as_ref());
    let want = format!(
        "{{\n  \"files\": {{\n    \"a.txt\": \"{}\",\n    \"b.txt\": \"{}\",\n    \"sub/c.txt\": \"{}\",\n    \"sub/manifest.json\": \"{}\"\n  }},\n  \"version\": \"1.2.3\"\n}}\n",
        h("a"),
        h("b"),
        h("c"),
        h("nested")
    );
    assert_eq!(text, want);
    fs::remove_dir_all(dir).unwrap();
}
