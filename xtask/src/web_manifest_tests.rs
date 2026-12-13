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
