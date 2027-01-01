//! `specls check`, as the CI runs it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Run `specls check` with `args` in `dir`, without the tools of the system: its exit code, and
/// its findings, but those that depend on rpm.
fn check(dir: &Path, args: &[&str]) -> (i32, Vec<String>) {
    // Like a released binary.
    let specls = std::env::var("SPECLS").unwrap_or(env!("CARGO_BIN_EXE_specls").into());
    let output = Command::new(specls)
        .args(["check", "--linter", "none", "--no-shellcheck"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap().replace('\\', "/");
    (output.status.code().unwrap(), text.lines().map(str::to_string).collect())
}

/// A directory with a spec that has an error, and one that has a warning.
fn directory(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("specls-check-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (spec, tag) in [("bad", "Source0: a\nSource0: b"), ("old", "Patch0: gone.patch")] {
        std::fs::create_dir_all(dir.join(spec)).unwrap();
        let text = format!("Name: {spec}\n{tag}\n%description\nd\n%prep\n%autosetup\n");
        std::fs::write(dir.join(spec).join(format!("{spec}.spec")), text).unwrap();
    }
    dir
}

const ERROR: &str = "bad/bad.spec:3:1: error: duplicate-number";
const WARNING: &str = "old/old.spec:2:1: warning: patch-not-found";

#[test]
fn the_specs_of_the_directories_are_checked() {
    let dir = directory("all");
    let (code, found) = check(&dir, &[]);
    assert_eq!(code, 1);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with(ERROR) && found[1].starts_with(WARNING), "{found:?}");
    assert_eq!(check(&dir, &["bad", "old/old.spec"]), (code, found.clone()));
    let (code, found) = check(&dir.join("old"), &["../bad"]);
    assert_eq!(code, 1);
    assert!(found[0].contains(ERROR), "{found:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_warnings_fail_with_strict_and_the_ignored_findings_never() {
    let dir = directory("strict");
    let (code, found) = check(&dir, &["old"]);
    assert_eq!((code, found.len()), (0, 1), "{found:?}");
    assert_eq!(check(&dir, &["--strict", "old"]).0, 1);
    assert_eq!(check(&dir, &["--strict", "--ignore", "patch-not-found", "old"]), (0, vec![]));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn nothing_to_check_is_a_failure() {
    let dir = directory("none");
    assert_eq!(check(&dir, &["gone.spec"]).0, 2);
    assert_eq!(check(&dir, &["--unknown"]).0, 2);
    std::fs::create_dir(dir.join("empty")).unwrap();
    assert_eq!(check(&dir, &["empty"]).0, 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_findings_are_printed_for_reviewdog() {
    let dir = directory("rdjsonl");
    // The columns are in bytes.
    let text = "Name: old\nRequires: b, \u{e9}, b\n%description\nd\n";
    std::fs::write(dir.join("old/old.spec"), text).unwrap();
    let (code, found) = check(&dir, &["--format", "rdjsonl", "bad"]);
    let found: serde_json::Value = serde_json::from_str(&found.join("")).unwrap();
    assert_eq!((code, &found["severity"]), (1, &"ERROR".into()));
    assert_eq!(found["code"]["value"], "duplicate-number");
    assert_eq!(found["location"]["path"], "bad/bad.spec");
    assert_eq!(found["location"]["range"]["start"], serde_json::json!({"line": 3, "column": 1}));
    let (_, found) = check(&dir, &["--format", "rdjsonl", "old"]);
    let found: serde_json::Value = serde_json::from_str(&found.join("")).unwrap();
    let range = serde_json::json!({
        "start": {"line": 2, "column": 18},
        "end": {"line": 2, "column": 19},
    });
    assert_eq!(found["location"]["range"], range);
    assert_eq!(check(&dir, &["--format", "xml", "bad"]).0, 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_syntax_of_alt_linux_is_accepted_in_its_specs() {
    let dir = directory("alt");
    for (name, release) in [("alt", "alt1"), ("other", "1")] {
        let text = format!("Name: x\nRelease: {release}\n%if_with a\n%endif\n");
        std::fs::write(dir.join(format!("{name}.spec")), text).unwrap();
    }
    let found = |mode: &[&str]| -> Vec<String> {
        let (_, found) = check(&dir, &[mode, &["alt.spec", "other.spec"]].concat());
        let only = |l: &String| l.contains("alt-linux-only");
        found.into_iter().filter(only).map(|l| l.split(':').next().unwrap().into()).collect()
    };
    assert_eq!(found(&["--alt-linux", "reject"]), ["alt.spec", "other.spec"]);
    assert_eq!(found(&["--alt-linux", "accept"]), [""; 0]);
    // On ALT Linux, both are accepted.
    assert!(!found(&[]).contains(&"alt.spec".to_string()));
    assert_eq!(check(&dir, &["--alt-linux", "maybe"]).0, 2);
    std::fs::remove_dir_all(&dir).unwrap();
}
