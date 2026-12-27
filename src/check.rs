//! `specls check`: the findings of the editor on the command line, for the CI.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use anyhow::{Context, Result, bail};
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position};
use serde_json::{Value, json};

use crate::lint::{self, Job};
use crate::repos::Repos;
use crate::workspace::Workspace;
use crate::{conditions, container, links};

/// How the findings are printed.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Format {
    #[default]
    Text,
    /// The JSON lines of reviewdog, which comments the changes on GitHub, GitLab and others.
    Rdjsonl,
}

/// Checks the specs `paths`, and those of the directories in it, by default the current one, and
/// prints their findings as `format`. The dependencies are also looked for in the specs of the current
/// directory, as an editor started there does. Returns whether there is no error, nor any warning
/// with `strict`.
pub fn run(
    paths: &[PathBuf],
    strict: bool,
    format: Format,
    mut options: crate::Options,
) -> Result<bool> {
    if let Some(message) = crate::missing_tools(&mut options) {
        eprintln!("{message}");
    }
    let cwd = std::env::current_dir()?;
    let scan = |dir: PathBuf| Workspace::scan(&[dir], &options.lint).specs();
    let here = [cwd.clone()];
    let mut specs = BTreeSet::new();
    for path in if paths.is_empty() { &here } else { paths } {
        let path = absolute(path).with_context(|| format!("no {}", path.display()))?;
        if path.is_dir() {
            specs.extend(scan(path));
        } else {
            specs.insert(path);
        }
    }
    if specs.is_empty() {
        bail!("no spec to check");
    }
    // The packages of the host may not be those of the distribution of the specs.
    let dependencies = (options.packages.is_some() || container::inside()).then(|| {
        let repos = Arc::new(Mutex::new(Repos::new(options.packages.clone())));
        let mut dependencies = lint::Dependencies::new(repos);
        dependencies.specs.extend(scan(cwd.clone()));
        dependencies
    });
    let count = specs.len();
    let (jobs, receiver) = mpsc::channel();
    jobs.send(Job::Files { paths: specs.into_iter().collect(), changed: false })?;
    jobs.send(Job::End)?;
    let (checked, errors, warnings) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let failed = Cell::new(false);
    let publish = |uri, _, mut diagnostics: Vec<Diagnostic>| {
        crate::filter(&mut diagnostics, &options.ignore);
        diagnostics.retain(|d| code(d) != conditions::INACTIVE);
        diagnostics.sort_by_key(|d| d.range.start);
        let file = links::uri_path(&uri).unwrap_or_default();
        let path = file.strip_prefix(&cwd).unwrap_or(&file);
        let text = match format {
            Format::Text => String::new(),
            Format::Rdjsonl => std::fs::read_to_string(&file).unwrap_or_default(),
        };
        let lines: Vec<&str> = text.split('\n').collect();
        for diagnostic in &diagnostics {
            match diagnostic.severity {
                Some(DiagnosticSeverity::ERROR) => errors.set(errors.get() + 1),
                Some(DiagnosticSeverity::WARNING) => warnings.set(warnings.get() + 1),
                _ => {}
            }
            // Without a panic when the reader leaves, like head.
            let _ = match format {
                Format::Text => writeln!(std::io::stdout(), "{}", line(path, diagnostic)),
                Format::Rdjsonl => {
                    writeln!(std::io::stdout(), "{}", rdjsonl(path, &lines, diagnostic))
                }
            };
        }
        checked.set(checked.get() + 1);
    };
    lint::lint_loop(receiver, &options.lint, dependencies, publish, |_| failed.set(true));
    let plural = |n: usize, what| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let (errors, warnings) = (errors.get(), warnings.get());
    eprintln!(
        "{} checked: {}, {}",
        plural(checked.get(), "spec"),
        plural(errors, "error"),
        plural(warnings, "warning")
    );
    // The lint thread told why on stderr.
    if failed.get() || checked.get() < count {
        bail!("some of the specs couldn't be checked");
    }
    Ok(errors == 0 && (!strict || warnings == 0))
}

/// `path` from the root, with its symbolic links, unless `..` could follow one.
fn absolute(path: &Path) -> Result<PathBuf> {
    let resolved = path.canonicalize()?;
    let parent = path.components().any(|c| c == Component::ParentDir);
    Ok(if parent { resolved } else { std::path::absolute(path)? })
}

fn code(diagnostic: &Diagnostic) -> &str {
    match &diagnostic.code {
        Some(NumberOrString::String(code)) => code,
        _ => "",
    }
}

/// `diagnostic` in the format of compilers. The code to give to `--ignore` starts its message.
fn line(path: &Path, diagnostic: &Diagnostic) -> String {
    let severity = match diagnostic.severity {
        Some(DiagnosticSeverity::ERROR) => "error",
        Some(DiagnosticSeverity::WARNING) => "warning",
        Some(DiagnosticSeverity::INFORMATION) => "info",
        _ => "hint",
    };
    let start = diagnostic.range.start;
    let message = diagnostic.message.split_whitespace().collect::<Vec<_>>().join(" ");
    let (row, column) = (start.line + 1, start.character + 1);
    format!("{}:{row}:{column}: {severity}: {message}", path.display())
}

/// `diagnostic`, on a spec of `lines`, in the format of reviewdog, whose columns are in bytes:
/// https://github.com/reviewdog/reviewdog/tree/master/proto/rdf
fn rdjsonl(path: &Path, lines: &[&str], diagnostic: &Diagnostic) -> Value {
    let position = |p: Position| {
        let line = lines.get(p.line as usize).copied().unwrap_or_default();
        let mut units = 0;
        let before = line.chars().take_while(|c| {
            units += c.len_utf16();
            units <= p.character as usize
        });
        json!({"line": p.line + 1, "column": before.map(char::len_utf8).sum::<usize>() + 1})
    };
    json!({
        "message": diagnostic.message,
        "location": {
            "path": path.to_string_lossy().replace(MAIN_SEPARATOR, "/"),
            "range": {
                "start": position(diagnostic.range.start),
                "end": position(diagnostic.range.end),
            },
        },
        "severity": match diagnostic.severity {
            Some(DiagnosticSeverity::ERROR) => "ERROR",
            Some(DiagnosticSeverity::WARNING) => "WARNING",
            _ => "INFO",
        },
        "source": {"name": diagnostic.source},
        "code": {"value": code(diagnostic)},
    })
}
