//! The server through the protocol, for the findings that depend on the order of the messages.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

/// The binary to test: that of `SPECLS`, like a released one, else the one of this build.
fn specls() -> String {
    std::env::var("SPECLS").unwrap_or(env!("CARGO_BIN_EXE_specls").into())
}

/// specls, with its messages read on a thread.
struct Server {
    child: Child,
    stdin: ChildStdin,
    messages: mpsc::Receiver<Value>,
    id: i64,
}

impl Server {
    fn start(args: &[&str]) -> Self {
        Self::start_in(Value::Null, args)
    }

    /// Start it with the workspace at the URI `root`, if any.
    fn start_in(root: Value, args: &[&str]) -> Self {
        Self::spawn(root, Command::new(specls()).args(args))
    }

    #[cfg(unix)]
    /// Start it with `script` as rpmlint, in `dir`.
    fn start_with_rpmlint(dir: &Path, script: &str) -> Self {
        let rpmlint = dir.join("rpmlint");
        std::fs::write(&rpmlint, format!("#!/bin/sh\n{script}")).unwrap();
        std::fs::set_permissions(&rpmlint, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        let mut command = Command::new(specls());
        command.args(["--linter", "rpmlint", "--no-shellcheck"]).env("PATH", path);
        Self::spawn(Value::Null, &mut command)
    }

    fn spawn(root: Value, command: &mut Command) -> Self {
        let mut child = command
            // A file without manual, for specls not to download one.
            .args(["--spec-doc", "none"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, messages) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if stdout.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    match line.trim().strip_prefix("Content-Length: ") {
                        Some(n) => length = n.parse().unwrap(),
                        None if line.trim().is_empty() => break,
                        None => {}
                    }
                }
                let mut body = vec![0; length];
                if stdout.read_exact(&mut body).is_err() {
                    return;
                }
                if sender.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        let mut server = Self { child, stdin, messages, id: 0 };
        server.request("initialize", json!({"capabilities": {}, "rootUri": root}));
        server.notify("initialized", json!({}));
        server
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.wait(|m| m["id"] == id)["result"].clone()
    }

    /// The next message `matches`, dropping those before it.
    fn wait(&mut self, matches: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.messages.recv_timeout(Duration::from_secs(20)).expect("no message");
            if matches(&message) {
                return message;
            }
        }
    }

    /// The next diagnostics of `uri`, for its `version`.
    fn diagnostics(&mut self, uri: &str, version: i64) -> Vec<Value> {
        let published = self.wait(|m| {
            m["method"] == "textDocument/publishDiagnostics"
                && m["params"]["uri"] == uri
                && m["params"]["version"] == version
        });
        published["params"]["diagnostics"].as_array().unwrap().clone()
    }

    fn open(&mut self, uri: &str, text: &str) {
        let document = json!({"uri": uri, "languageId": "rpmspec", "version": 1, "text": text});
        self.notify("textDocument/didOpen", json!({"textDocument": document}));
    }

    /// Insert `text` at the end of `line`, or as a line before it when it ends one.
    fn insert(&mut self, uri: &str, version: i64, line: u32, text: &str) {
        let character = if text.ends_with('\n') { 0 } else { 999 };
        let at = json!({"line": line, "character": character});
        let change = json!({"textDocument": {"uri": uri, "version": version},
            "contentChanges": [{"range": {"start": at, "end": at}, "text": text}]});
        self.notify("textDocument/didChange", change);
    }

    /// The titles of the actions on `diagnostic`, as the editor holds it.
    fn actions(&mut self, uri: &str, diagnostic: &Value) -> Vec<String> {
        let params = json!({
            "textDocument": {"uri": uri},
            "range": diagnostic["range"],
            "context": {"diagnostics": [diagnostic]},
        });
        let actions = self.request("textDocument/codeAction", params);
        actions.as_array().unwrap().iter().map(|a| a["title"].as_str().unwrap().into()).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An empty directory for the files of the test `name`.
fn directory(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("specls-lsp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn uri(path: &Path) -> String {
    url::Url::from_file_path(path).unwrap().into()
}

fn with_code<'a>(diagnostics: &'a [Value], code: &str) -> Vec<&'a Value> {
    diagnostics.iter().filter(|d| d["code"] == code).collect()
}

#[cfg(unix)]
#[test]
fn the_findings_of_specls_do_not_wait_for_the_linter() {
    let dir = directory("order");
    let spec = uri(&dir.join("foo.spec"));
    let mut server =
        Server::start_with_rpmlint(&dir, "sleep 0.3; echo 'foo.spec:1: W: no-license'");
    server.open(&spec, "Name: foo\nBuildRequires: gcc\nBuildRequires: gcc\n");
    let found = server.diagnostics(&spec, 1);
    assert_eq!(with_code(&found, "duplicate-dependency").len(), 1);
    assert!(with_code(&found, "no-license").is_empty());
    let found = server.diagnostics(&spec, 1);
    assert_eq!(with_code(&found, "duplicate-dependency").len(), 1);
    assert_eq!(with_code(&found, "no-license").len(), 1);
    // The finding of the linter stays while it runs again.
    server.insert(&spec, 2, 2, "BuildRequires: g++\n");
    for _ in 0..2 {
        assert_eq!(with_code(&server.diagnostics(&spec, 2), "no-license").len(), 1);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn an_error_of_rpm_replaces_the_syntax_error_of_the_line_typed() {
    let dir = directory("typed");
    let spec = uri(&dir.join("foo.spec"));
    // An error on the lines without a version.
    let script = "sleep 0.3; for f; do :; done; grep -n '<$' \"$f\" | sed 's/:.*/: E: specfile-error error: Version required/; s/^/foo.spec:/'";
    let mut server = Server::start_with_rpmlint(&dir, script);
    server.open(&spec, "Name: foo\nRequires: bar\nVersion: 1\n");
    let codes = |server: &mut Server, version| {
        let found = server.diagnostics(&spec, version);
        ["syntax-error", "specfile-error"].map(|code| with_code(&found, code).len())
    };
    assert_eq!([codes(&mut server, 1), codes(&mut server, 1)], [[0, 0], [0, 0]]);
    server.insert(&spec, 2, 1, " <");
    assert_eq!([codes(&mut server, 2), codes(&mut server, 2)], [[0, 0], [0, 1]]);
    // The finding of rpm stays until the linter ends.
    server.insert(&spec, 3, 1, " 2");
    assert_eq!([codes(&mut server, 3), codes(&mut server, 3)], [[0, 1], [0, 0]]);
    // What rpm accepts is still reported, and at once on the other lines.
    server.insert(&spec, 4, 2, "%if 1\n");
    assert_eq!([codes(&mut server, 4), codes(&mut server, 4)], [[0, 0], [1, 0]]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_duplicate_is_removed_only_while_it_is_one() {
    let dir = directory("removal");
    let spec = uri(&dir.join("foo.spec"));
    let mut server = Server::start(&["--linter", "none", "--no-shellcheck"]);
    // The second Summary stays a finding, after the change.
    server
        .open(&spec, "Name: foo\nBuildRequires: gcc\nBuildRequires: gcc\nSummary: a\nSummary: b\n");
    let found = server.diagnostics(&spec, 1);
    let duplicate = with_code(&found, "duplicate-dependency")[0].clone();
    let removal = |actions: Vec<String>| actions.into_iter().filter(|a| a.starts_with("Remove"));
    let removals: Vec<String> = removal(server.actions(&spec, &duplicate)).collect();
    assert_eq!(removals, ["Remove the duplicate gcc"]);
    // The second gcc becomes gdb: the editor still holds its finding, once the change is linted.
    let range = json!({"start": {"line": 2, "character": 15}, "end": {"line": 2, "character": 18}});
    let change = json!({"textDocument": {"uri": spec, "version": 2},
        "contentChanges": [{"range": range, "text": "gdb"}]});
    server.notify("textDocument/didChange", change);
    let found = server.diagnostics(&spec, 2);
    assert!(with_code(&found, "duplicate-dependency").is_empty());
    assert_eq!(with_code(&found, "second-tag").len(), 1);
    assert_eq!(removal(server.actions(&spec, &duplicate)).count(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_spec_created_on_disk_provides_its_packages_to_the_open_ones() {
    let dir = directory("created");
    std::fs::write(dir.join("packages"), "bash\t5.0-1\tshell\tbash\n").unwrap();
    let packages = dir.join("packages").display().to_string();
    let mut server =
        Server::start(&["--linter", "none", "--no-shellcheck", "--packages", &packages]);
    let spec = uri(&dir.join("a.spec"));
    server.open(&spec, "Name: a\nRequires: newprovider\n");
    assert_eq!(with_code(&server.diagnostics(&spec, 1), "package-not-found").len(), 1);
    std::fs::write(dir.join("b.spec"), "Name: newprovider\n").unwrap();
    let created = json!({"changes": [{"uri": uri(&dir.join("b.spec")), "type": 1}]});
    server.notify("workspace/didChangeWatchedFiles", created);
    assert!(with_code(&server.diagnostics(&spec, 1), "package-not-found").is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_dependency_the_workspace_builds_is_described_from_its_spec() {
    let dir = directory("described");
    std::fs::create_dir_all(dir.join("base/b")).unwrap();
    std::fs::write(dir.join("packages"), "b-libs\t9-9\tupstream\t\n").unwrap();
    let b = "Name: b\nVersion: 1\nRelease: 2\nSummary: B\n%package libs\nSummary: Old\n";
    std::fs::write(dir.join("base/b/b.spec"), b).unwrap();
    let packages = dir.join("packages").display().to_string();
    let args = ["--linter", "none", "--no-shellcheck", "--packages", &packages];
    let mut server = Server::start_in(json!(uri(&dir)), &args);
    let spec = uri(&dir.join("a.spec"));
    server.open(&spec, "Name: a\nRequires: b-libs\n");
    let hover = json!({"textDocument": {"uri": spec}, "position": {"line": 1, "character": 12}});
    let text = |server: &mut Server| {
        let result = server.request("textDocument/hover", hover.clone());
        result["contents"]["value"].as_str().unwrap_or_default().to_string()
    };
    assert!(text(&mut server).ends_with("`b-libs` 1-2, built by `base/b/b.spec`\n\nOld"));
    // The text of the editor wins over the file.
    server.open(&uri(&dir.join("base/b/b.spec")), &b.replace("Old", "New"));
    assert!(text(&mut server).ends_with("`b-libs` 1-2, built by `base/b/b.spec`\n\nNew"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_typo_in_the_name_of_a_package_or_a_macro_is_fixed() {
    let dir = directory("typos");
    std::fs::write(dir.join("packages"), "openssl-devel\t3-1\ts\t\ngcc\t1-1\tg\t\n").unwrap();
    std::fs::write(dir.join("bar.spec"), "Name: barista\n").unwrap();
    let packages = dir.join("packages");
    let mut server = Server::start_in(
        json!(uri(&dir)),
        &["--linter", "none", "--no-shellcheck", "--packages", packages.to_str().unwrap()],
    );
    let foo = uri(&dir.join("foo.spec"));
    server.open(
        &foo,
        "%global libname x\nName: foo\nBuildRequires: opensl-devel, barsita\nSummary: %{libnmae}\n",
    );
    let found = server.diagnostics(&foo, 1);
    let missing = with_code(&found, "package-not-found");
    let titles = |titles: Vec<String>| -> Vec<String> {
        titles.into_iter().filter(|t| t.starts_with("Change ")).collect()
    };
    let packages = titles(server.actions(&foo, missing[0]));
    assert_eq!(packages, ["Change opensl-devel to openssl-devel"]);
    assert_eq!(titles(server.actions(&foo, missing[1])), ["Change barsita to barista"]);
    // It takes the macros of rpm.
    if cfg!(target_os = "linux") {
        let undefined = with_code(&found, "undefined-macro");
        let macros = titles(server.actions(&foo, undefined[0]));
        assert!(macros.contains(&"Change libnmae to libname".to_string()), "{macros:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_closed_spec_is_checked_again_when_a_package_it_needs_is_renamed() {
    let dir = directory("renamed");
    std::fs::write(dir.join("packages"), "gcc\t1-1\tg\t\n").unwrap();
    let foo = "Name: foo\nVersion: 1\n%package libs\nSummary: l\n";
    std::fs::write(dir.join("foo.spec"), foo).unwrap();
    std::fs::write(dir.join("bar.spec"), "Name: bar\nRequires: foo-libs\n").unwrap();
    std::fs::write(dir.join("baz.spec"), "Name: baz\nRequires: gcc, foo = 1\n").unwrap();
    let packages = dir.join("packages");
    let mut server = Server::start_in(
        json!(uri(&dir)),
        &["--linter", "none", "--no-shellcheck", "--packages", packages.to_str().unwrap()],
    );
    let (foo_uri, bar, baz) =
        (uri(&dir.join("foo.spec")), uri(&dir.join("bar.spec")), uri(&dir.join("baz.spec")));
    let found = |server: &mut Server, spec: &str, code: &str| {
        server.wait(|m| {
            let diagnostics = m["params"]["diagnostics"].as_array();
            m["params"]["uri"] == *spec
                && diagnostics.is_some_and(|d| with_code(d, code).len() == 1)
        })
    };
    server.open(&foo_uri, foo);
    server.diagnostics(&foo_uri, 1);
    server.insert(&foo_uri, 2, 2, "2");
    found(&mut server, &bar, "package-not-found");
    server.insert(&foo_uri, 3, 1, "2");
    found(&mut server, &baz, "version-not-available");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_open_spec_is_the_one_on_disk_however_its_uri_is_encoded() {
    let dir = directory("encoded+");
    let text = "Name: foo\nRequires: gcc\nRequires: gcc\n";
    std::fs::write(dir.join("foo.spec"), text).unwrap();
    // As VS Code encodes it.
    let root = uri(&dir).replace('+', "%2B");
    let mut server = Server::start(&["--linter", "none", "--no-shellcheck"]);
    let spec = format!("{root}/foo.spec");
    server.open(&spec, "Name: foo\n");
    server.diagnostics(&uri(&dir.join("foo.spec")), 1);
    // The text of the editor still wins over the file, once checked again.
    let changed = json!({"changes": [{"uri": spec, "type": 2}]});
    server.notify("workspace/didChangeWatchedFiles", changed);
    let published = server.wait(|m| m["method"] == "textDocument/publishDiagnostics");
    assert_eq!(published["params"]["version"], 1, "{published}");
    assert!(
        server
            .request("textDocument/documentSymbol", json!({"textDocument": {"uri": spec}}))
            .is_array()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
