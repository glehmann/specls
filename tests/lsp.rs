//! The server through the protocol, for the findings that depend on the order of the messages.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

/// specls, with its messages read on a thread.
struct Server {
    child: Child,
    stdin: ChildStdin,
    messages: mpsc::Receiver<Value>,
    id: i64,
}

impl Server {
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_specls"))
            .args(args)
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
        server.request("initialize", json!({"capabilities": {}, "rootUri": null}));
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
    format!("file://{}", path.display())
}

fn with_code<'a>(diagnostics: &'a [Value], code: &str) -> Vec<&'a Value> {
    diagnostics.iter().filter(|d| d["code"] == code).collect()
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
