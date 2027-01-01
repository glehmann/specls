//! Linting with rpmlint, or rpmcrab, on a background thread.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow};
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range, Uri};
use serde::Deserialize;

use crate::conditions::INACTIVE;
use crate::document::Document;

/// How long the documents must stay unchanged before they are linted.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// The linter, and its configuration beyond what it finds on its own.
pub struct Config {
    pub linter: Linter,
    /// A configuration file or directory (`-c`).
    pub config: Option<PathBuf>,
    /// A directory of the filters of each package, `<package>.rpmlintrc`,
    /// the package named after the directory of its spec, loaded after the
    /// rpmlintrc files beside the spec.
    pub rpmlintrc_dir: Option<PathBuf>,
    /// Whether shellcheck checks the scripts of the specs.
    pub shellcheck: bool,
    /// Whether specls reports its own findings, beyond the syntax errors
    /// and the inactive branches.
    pub checks: bool,
    /// Whether the specs may have the syntax of ALT Linux.
    pub alt: crate::alt::Syntax,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            linter: Linter::default(),
            config: None,
            rpmlintrc_dir: None,
            shellcheck: true,
            checks: true,
            alt: Default::default(),
        }
    }
}

impl Config {
    /// The rpmlintrc of the package of `spec` in the rpmlintrc directory.
    pub fn package_rpmlintrc(&self, spec: &Path) -> Option<PathBuf> {
        let package = spec.parent()?.file_name()?.to_string_lossy();
        Some(self.rpmlintrc_dir.as_ref()?.join(format!("{package}.rpmlintrc")))
    }

    /// The linter's arguments, with the filters of `rpmlintrcs`.
    fn args(&self, rpmlintrcs: &[PathBuf]) -> Vec<PathBuf> {
        let mut args = vec![PathBuf::from("--ignore-unused-rpmlintrc")];
        if let Some(config) = &self.config {
            args.extend([PathBuf::from("-c"), config.clone()]);
        }
        for rc in rpmlintrcs {
            args.extend([PathBuf::from("-r"), rc.clone()]);
        }
        args
    }

    /// The rpmlintrc files beside `spec`, then the package's: the linter
    /// lints a copy of the spec, so they are given.
    fn rpmlintrcs(&self, spec: &Path) -> Vec<PathBuf> {
        let mut files = spec.parent().map(rpmlintrc_files).unwrap_or_default();
        files.extend(self.package_rpmlintrc(spec).filter(|p| p.is_file()));
        files
    }

    /// The lines of the rpmlintrc files of `spec` that call `functions`, for
    /// rpmlint, which loads only the last file it is given before 2.9.
    fn filters(&self, spec: &Path, functions: &[&str]) -> String {
        let read = |file| std::fs::read_to_string(file).unwrap_or_default();
        let texts: Vec<String> = self.rpmlintrcs(spec).into_iter().map(read).collect();
        let lines = texts.iter().flat_map(|text| text.lines().map(str::trim));
        lines
            .filter(|line| functions.iter().any(|f| line.starts_with(f)))
            .map(|line| format!("{line}\n"))
            .collect()
    }

    /// The linter's explanation of a check (`--explain`), without the
    /// leading `check:` line.
    pub fn explain(&self, check: &str) -> Result<String> {
        let name = self.linter.name();
        if self.linter == Linter::None {
            return Err(anyhow!("no linter explains {check}"));
        }
        let output = Command::new(name)
            .args(["--explain", check])
            .output()
            .with_context(|| format!("running {name}"))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let text = text.split_once('\n').map_or("", |(_, rest)| rest).trim();
        if text.is_empty() || text.starts_with("Unknown message") {
            return Err(anyhow!("{name} has no explanation for {check}"));
        }
        Ok(text.to_string())
    }
}

#[derive(Default, PartialEq, Clone, Copy)]
pub enum Linter {
    /// rpm parses the spec, which runs its shell and Lua code as it is
    /// typed: on trusted specs, or in a container.
    Rpmlint,
    /// A rewrite of rpmlint: rpm parses the spec too.
    Rpmcrab,
    /// No linter: specls reports rpm's parse warnings itself. It is the
    /// default outside a container, as it runs no code of the specs.
    #[default]
    None,
}

impl Linter {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rpmcrab => "rpmcrab",
            Self::Rpmlint => "rpmlint",
            Self::None => "none",
        }
    }
}

/// The rpmlintrc files of `dir`, in the order rpmcrab loads them:
/// `*.rpmlintrc`, then `*-rpmlintrc`, each sorted.
pub fn rpmlintrc_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    files.retain(|p| p.is_file());
    files.sort();
    [".rpmlintrc", "-rpmlintrc"]
        .iter()
        .flat_map(|suffix| files.iter().filter(move |p| p.to_string_lossy().ends_with(suffix)))
        .cloned()
        .collect()
}

/// The names of the packages a spec builds, with their versions.
type Names = Vec<(String, String)>;

fn built(doc: &Document) -> Names {
    crate::packages::Packages::of(doc).built.into_iter().map(|b| (b.name, b.version)).collect()
}

/// What a spec on disk builds, and requires, as of its modification time.
#[derive(Default)]
struct OnDisk {
    modified: Option<SystemTime>,
    built: Names,
    required: Names,
}

/// Work for the lint thread.
pub enum Job {
    /// The text of an open document, linted once it stops changing, and its
    /// syntax errors `held` back until the linter ends, as they are being typed.
    Lint { uri: Uri, version: i32, text: String, held: Vec<Diagnostic> },
    /// A document closed: its spec is linted as it is on disk again.
    Close(Uri),
    /// Specs to lint as they are on disk, but those open, of which the text
    /// is: when nothing else is to lint, as the open documents come first.
    /// They are those of the workspace at startup, or else those that
    /// `changed` since, of which those not seen yet are new.
    Files { paths: Vec<PathBuf>, changed: bool },
    /// Nothing comes after: the loop ends once the specs are linted.
    End,
}

/// What checks the dependencies: the packages of the repositories, and those
/// the specs of the workspace build.
pub struct Dependencies {
    repos: Arc<Mutex<crate::repos::Repos>>,
    /// The specs of the workspace.
    pub specs: BTreeSet<PathBuf>,
    on_disk: HashMap<PathBuf, OnDisk>,
    /// The packages each spec checked builds, by URI, as of its last check.
    provided: HashMap<String, Names>,
}

impl Dependencies {
    pub fn new(repos: Arc<Mutex<crate::repos::Repos>>) -> Self {
        Self { repos, specs: BTreeSet::new(), on_disk: HashMap::new(), provided: HashMap::new() }
    }

    /// The packages `doc` builds that changed since its last check, for the
    /// other specs to be checked again. Those of a spec checked for the
    /// first time change when it is `new`: opened, as it may not be on disk,
    /// or created since startup. The others are those of the workspace,
    /// which the specs checked before them already saw on disk.
    fn provides(&mut self, doc: &Document, new: bool) -> Names {
        let names = built(doc);
        let before = self.provided.insert(doc.uri.as_str().to_string(), names.clone());
        if before.is_none() && !new {
            return Names::new();
        }
        let before = before.unwrap_or_default();
        let gone = before.iter().filter(|b| !names.contains(b)).cloned();
        gone.chain(names.iter().filter(|n| !before.contains(n)).cloned()).collect()
    }

    /// The specs on disk that require one of the packages `changed`: of any
    /// version, only when the package came or went.
    fn dependents(&self, changed: &Names) -> Vec<PathBuf> {
        let mut times: HashMap<&str, usize> = HashMap::new();
        for (name, _) in changed {
            *times.entry(name).or_default() += 1;
        }
        // Twice, with the version before and the one after.
        let affects = |(name, version): &(String, String)| {
            times.get(name.as_str()).is_some_and(|&n| n == 1 || !version.is_empty())
        };
        let requires = |path: &&PathBuf| {
            self.on_disk.get(*path).is_some_and(|spec| spec.required.iter().any(affects))
        };
        self.specs.iter().filter(requires).cloned().collect()
    }

    /// The diagnostics of the dependencies of `doc` no package provides, or
    /// not in the version required, with
    /// the specs `open` as they are in the editor.
    fn check(
        &mut self,
        doc: &Document,
        parser: &mut tree_sitter::Parser,
        open: &HashMap<String, (Uri, i32, String)>,
    ) -> Vec<Diagnostic> {
        let names = built;
        let mut built = names(doc);
        let mut open_paths = HashSet::new();
        for (uri, _, text) in open.values() {
            open_paths.extend(crate::links::uri_path(uri));
            built
                .extend(Document::new(parser, uri.clone(), 0, text.clone()).iter().flat_map(names));
        }
        for path in self.specs.iter().filter(|p| !open_paths.contains(*p)) {
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            if self.on_disk.get(path).is_none_or(|spec| spec.modified != modified) {
                let doc = std::fs::read_to_string(path).ok().and_then(|text| {
                    Document::new(parser, crate::links::file_uri(path)?, 0, text).ok()
                });
                let spec = doc.map(|doc| crate::packages::Packages::of(&doc)).map(|p| OnDisk {
                    modified,
                    built: p.built.into_iter().map(|b| (b.name, b.version)).collect(),
                    required: p.required.into_iter().map(|r| (r.name, r.version)).collect(),
                });
                let spec = spec.unwrap_or(OnDisk { modified, ..Default::default() });
                self.on_disk.insert(path.clone(), spec);
            }
            built.extend(self.on_disk[path].built.iter().cloned());
        }
        let mut versions: HashMap<String, Vec<String>> = HashMap::new();
        for (name, version) in built {
            versions.entry(name).or_default().push(version);
        }
        let Ok(mut repos) = self.repos.lock() else { return Vec::new() };
        crate::checks::missing_packages(doc, &versions, repos.available())
    }

    /// Turn the undefined macros of `diagnostics` that a package of the
    /// repositories defines into hints naming it.
    fn macros_of_packages(&self, doc: &Document, diagnostics: &mut [Diagnostic]) {
        if let Ok(mut repos) = self.repos.lock() {
            crate::checks::macros_of_packages(doc, diagnostics, repos.available());
        }
    }
}

/// Add to `files` the specs on disk to check again, as they require one of the
/// packages `changed`, but those open.
fn requeue(
    files: &mut VecDeque<PathBuf>,
    dependencies: Option<&Dependencies>,
    open: &HashMap<String, (Uri, i32, String)>,
    changed: &Names,
) {
    let paths = dependencies.map(|d| d.dependents(changed)).unwrap_or_default();
    let open: HashSet<PathBuf> =
        open.values().filter_map(|(uri, ..)| crate::links::uri_path(uri)).collect();
    let paths: Vec<PathBuf> =
        paths.into_iter().filter(|p| !open.contains(p) && !files.contains(p)).collect();
    files.extend(paths);
}

/// Lint the latest text of each changed document once no change has come in
/// for [`DEBOUNCE`], and the specs on disk in between, until the job channel
/// closes, or [`Job::End`], handing each document's diagnostics, and its version, to
/// `publish`: those of an open document twice, first with the previous
/// findings of the linter, as it is slower. With `dependencies`, the dependencies no package provides are
/// reported too. `warn` tells the user the first failure of the linter.
pub fn lint_loop(
    jobs: mpsc::Receiver<Job>,
    config: &Config,
    mut dependencies: Option<Dependencies>,
    publish: impl Fn(Uri, Option<i32>, Vec<Diagnostic>),
    warn: impl Fn(&str),
) {
    // Keyed by the URI's text: `Uri` has interior mutability.
    let mut open: HashMap<String, (Uri, i32, String)> = HashMap::new();
    let mut pending: HashSet<String> = HashSet::new();
    let mut files: VecDeque<PathBuf> = VecDeque::new();
    // The specs that changed on disk since startup, to lint.
    let mut fresh: HashSet<PathBuf> = HashSet::new();
    let mut parser = tree_sitter::Parser::new();
    if let Err(e) = parser.set_language(&crate::RPMSPEC.into()) {
        eprintln!("specls: loading the spec grammar: {e}");
    }
    // The macros rpm defines, for the undefined ones, once asked for.
    let mut rpm: Option<Option<crate::sysmacros::Rpm>> = None;
    // Off once shellcheck fails, not to report it on every change.
    let mut shellcheck = config.shellcheck;
    let mut warned = false;
    // The syntax errors held back in the open documents.
    let held: RefCell<HashMap<String, Vec<Diagnostic>>> = RefCell::default();
    // The latest findings of the linter, of shellcheck and of rpm, by URI.
    let mut tools: HashMap<String, Vec<Diagnostic>> = HashMap::new();
    // specls's own findings, then those of the linter and of shellcheck, which are slower.
    let mut run = |open: &HashMap<String, (Uri, i32, String)>,
                   dependencies: &mut Option<Dependencies>,
                   uri: &Uri,
                   version: Option<i32>,
                   text: &str,
                   new: bool| {
        // A bug of a check, on one spec, leaves the others checked.
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut diagnostics = Vec::new();
            let mut changed = Names::new();
            let mut inactive: Vec<Range> = Vec::new();
            let rpm = rpm.get_or_insert_with(|| {
                crate::sysmacros::Rpm::load()
                    .map_err(|e| eprintln!("specls: reading rpm's macros: {e:#}"))
                    .ok()
            });
            let doc =
                Document::new(&mut parser, uri.clone(), version.unwrap_or(0), text.to_string());
            if let Ok(doc) = &doc {
                if config.checks {
                    diagnostics.extend(crate::checks::diagnostics(doc, rpm.as_ref()));
                } else {
                    diagnostics.extend(crate::checks::syntax(doc));
                    let inactive =
                        rpm.iter().flat_map(|r| crate::conditions::inactive(doc, &r.macros));
                    diagnostics.extend(inactive);
                }
                inactive = diagnostics
                    .iter()
                    .filter(|d| d.code == Some(NumberOrString::String(INACTIVE.into())))
                    .map(|d| d.range)
                    .collect();
                // Like the syntax errors, without the checks too.
                diagnostics.extend(crate::alt::diagnostics(
                    doc,
                    config.alt,
                    rpm.as_ref(),
                    &inactive,
                ));
            }
            let active = |d: &Diagnostic| {
                !inactive.iter().any(|r| r.start <= d.range.start && d.range.end <= r.end)
            };
            if let (Ok(doc), Some(dependencies)) =
                (&doc, dependencies.as_mut().filter(|_| config.checks))
            {
                changed = dependencies.provides(doc, new || open.contains_key(uri.as_str()));
                dependencies.macros_of_packages(doc, &mut diagnostics);
                // The branches the build skips may name the packages of another distribution.
                diagnostics
                    .extend(dependencies.check(doc, &mut parser, open).into_iter().filter(active));
            }
            // Those of an open spec at once, with the latest of the tools until they end.
            if version.is_some() && (config.linter != Linter::None || shellcheck) {
                let held = held.borrow().get(uri.as_str()).cloned().unwrap_or_default();
                let latest = tools.get(uri.as_str()).into_iter().flatten();
                let found = diagnostics.iter().filter(|d| !held.contains(d)).chain(latest);
                publish(uri.clone(), version, found.cloned().collect());
            }
            let linted = lint(uri, text, config);
            // The linter has rpm parse the spec, and reports rpm's warnings.
            let parsed = config.linter != Linter::None && linted.is_ok();
            let mut found = linted.unwrap_or_else(|e| {
                eprintln!("specls: linting {}: {e:#}", uri.as_str());
                if !std::mem::replace(&mut warned, true) {
                    warn(&format!("specls can't lint {}: {e:#}", uri.as_str()));
                }
                Vec::new()
            });
            if let Ok(doc) = &doc {
                if !parsed && config.checks {
                    let warnings = crate::warnings::diagnostics(doc, rpm.as_ref());
                    found.extend(warnings.into_iter().filter(active));
                }
                if shellcheck {
                    match crate::shellcheck::check(doc, &inactive, rpm.as_ref()) {
                        Ok(scripts) => found.extend(scripts),
                        Err(e) => {
                            eprintln!("specls: {e:#}");
                            shellcheck = false;
                        }
                    }
                }
            }
            diagnostics.extend(found.iter().cloned());
            tools.insert(uri.as_str().to_string(), found);
            (diagnostics, changed)
        }));
        match checked {
            Ok((diagnostics, changed)) => {
                publish(uri.clone(), version, diagnostics);
                changed
            }
            Err(_) => {
                eprintln!("specls: checking {} failed: see the panic above", uri.as_str());
                Names::new()
            }
        }
    };
    // The open specs but `checked`, to check again when the packages of a spec change, which
    // they may require. Those on disk come after, when they require them.
    let others = |open: &HashMap<String, (Uri, i32, String)>, checked: &[String]| -> Vec<String> {
        open.keys().filter(|key| !checked.contains(key)).cloned().collect()
    };
    let mut last = false;
    loop {
        let job = if !pending.is_empty() {
            match jobs.recv_timeout(DEBOUNCE) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    let checked: Vec<String> = pending.drain().collect();
                    let mut changed = Names::new();
                    for (uri, version, text) in checked.iter().filter_map(|key| open.get(key)) {
                        changed.extend(run(
                            &open,
                            &mut dependencies,
                            uri,
                            Some(*version),
                            text,
                            true,
                        ));
                    }
                    if !changed.is_empty() {
                        pending.extend(others(&open, &checked));
                        requeue(&mut files, dependencies.as_ref(), &open, &changed);
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else if let Some(path) = files.front().cloned() {
            match jobs.try_recv() {
                Ok(job) => job,
                Err(TryRecvError::Empty) => {
                    files.pop_front();
                    let Some(uri) = crate::links::file_uri(&path) else { continue };
                    let key = uri.as_str().to_string();
                    let new = fresh.remove(&path);
                    let changed = if let Some((uri, version, text)) = open.get(uri.as_str()) {
                        run(&open, &mut dependencies, uri, Some(*version), text, true)
                    } else {
                        match std::fs::read_to_string(&path) {
                            Ok(text) => run(&open, &mut dependencies, &uri, None, &text, new),
                            // Gone, with its findings and its packages.
                            Err(_) => {
                                publish(uri, None, Vec::new());
                                dependencies
                                    .as_mut()
                                    .and_then(|d| d.provided.remove(&key))
                                    .unwrap_or_default()
                            }
                        }
                    };
                    if !changed.is_empty() {
                        pending.extend(others(&open, &[key]));
                        requeue(&mut files, dependencies.as_ref(), &open, &changed);
                    }
                    continue;
                }
                Err(TryRecvError::Disconnected) => return,
            }
        } else if last {
            return;
        } else {
            match jobs.recv() {
                Ok(job) => job,
                Err(_) => return,
            }
        };
        match job {
            Job::Lint { uri, version, text, held: syntax } => {
                let key = uri.as_str().to_string();
                held.borrow_mut().insert(key.clone(), syntax);
                pending.insert(key.clone());
                open.insert(key, (uri, version, text));
            }
            Job::Close(uri) => {
                pending.remove(uri.as_str());
                open.remove(uri.as_str());
                let path = url::Url::parse(uri.as_str()).ok().and_then(|u| u.to_file_path().ok());
                files.extend(path.filter(|p| !files.contains(p)));
            }
            Job::End => last = true,
            Job::Files { paths, changed } => {
                if let Some(dependencies) = &mut dependencies {
                    dependencies.specs.extend(paths.iter().cloned());
                }
                if changed {
                    fresh.extend(paths.iter().cloned());
                }
                for path in paths {
                    if !files.contains(&path) {
                        files.push_back(path);
                    }
                }
            }
        }
    }
}

/// rpmcrab's `--format json` report, reduced to what the diagnostics use.
#[derive(Deserialize)]
struct Report {
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
struct Finding {
    level: String,
    check: String,
    line: Option<u32>,
    details: Vec<String>,
}

/// Lint `text` as the spec at `uri`. The filters unused, like those of the
/// binary packages, are not reported.
fn lint(uri: &Uri, text: &str, config: &Config) -> Result<Vec<Diagnostic>> {
    let path =
        url::Url::parse(uri.as_str())?.to_file_path().map_err(|()| anyhow!("not a file URI"))?;
    let findings = match config.linter {
        Linter::Rpmcrab => rpmcrab(&path, text, config)?,
        Linter::Rpmlint => rpmlint(&path, text, config)?,
        Linter::None => Vec::new(),
    };
    let lines: Vec<&str> = text.lines().collect();
    let source = config.linter.name();
    Ok(findings.into_iter().map(|finding| diagnostic(finding, &lines, source)).collect())
}

/// rpmcrab's findings, from a copy of the spec, as it reads no stdin, like
/// rpmlint's. rpm parses the copy, which runs its shell and Lua code.
fn rpmcrab(path: &Path, text: &str, config: &Config) -> Result<Vec<Finding>> {
    let (dir, copy) = buffer_copy(path, text, "lint")?;
    let output = Command::new("rpmcrab")
        .args(["--format", "json", "--no-time-report"])
        .args(config.args(&config.rpmlintrcs(path)))
        .arg(&copy)
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    let output = output.context("running rpmcrab")?;
    let report: Report = serde_json::from_slice(&output.stdout).with_context(|| {
        format!("reading rpmcrab's report: {}", String::from_utf8_lossy(&output.stderr).trim())
    })?;
    let spec_dir = path.parent().ok_or_else(|| anyhow!("no directory"))?.to_string_lossy();
    let mut findings = report.findings;
    for detail in findings.iter_mut().flat_map(|f| f.details.iter_mut()) {
        *detail = detail.replace(&*dir.to_string_lossy(), &spec_dir);
    }
    Ok(findings)
}

/// rpmlint's findings, from a copy of the spec, as it reads no stdin, in a
/// directory of its own linking to the other files of the spec's, its
/// sources, for `%include %{SOURCE1}`: the directory is replaced by the
/// spec's in the details.
/// A copy of `text`, the buffer of the spec at `path`, in a new directory
/// named after `tag`, of links to the other files beside the spec, for
/// `%include %{SOURCE1}`: the directory and the copy.
pub fn buffer_copy(path: &Path, text: &str, tag: &str) -> Result<(PathBuf, PathBuf)> {
    let name = path.file_name().ok_or_else(|| anyhow!("no file name"))?;
    let spec_dir = path.parent().ok_or_else(|| anyhow!("no directory"))?;
    let dir = std::env::temp_dir().join(format!("specls-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    for entry in std::fs::read_dir(spec_dir).into_iter().flatten().flatten() {
        if entry.file_name() != name {
            #[cfg(unix)]
            use std::os::unix::fs::symlink;
            #[cfg(windows)]
            use std::os::windows::fs::symlink_file as symlink;
            let _ = symlink(entry.path(), dir.join(entry.file_name()));
        }
    }
    let copy = dir.join(name);
    std::fs::write(&copy, text).with_context(|| format!("writing {}", copy.display()))?;
    Ok((dir, copy))
}

/// Whether rpmlint is version 1, as in Mageia or EL9: it has other options
/// than rpmlint 2, and no TOML configuration.
static RPMLINT1: LazyLock<bool> = LazyLock::new(|| {
    Command::new("rpmlint")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.stdout.starts_with(b"rpmlint version 1."))
});

fn rpmlint(path: &Path, text: &str, config: &Config) -> Result<Vec<Finding>> {
    let name = path.file_name().ok_or_else(|| anyhow!("no file name"))?.to_string_lossy();
    let spec_dir = path.parent().ok_or_else(|| anyhow!("no directory"))?;
    let (dir, copy) = buffer_copy(path, text, "lint")?;
    let filters = dir.join("specls-filters");
    let mut cmd = Command::new("rpmlint");
    // rpmlint 1 loads nothing of a file calling a function it doesn't know, like setBadness.
    if *RPMLINT1 {
        std::fs::write(&filters, config.filters(path, &["addFilter"]))?;
        cmd.arg("-f").arg(filters);
    } else {
        std::fs::write(&filters, config.filters(path, &["addFilter", "setBadness"]))?;
        cmd.args(config.args(&[filters]));
    }
    let output = cmd.arg(&copy).output();
    let _ = std::fs::remove_dir_all(&dir);
    let output = output.context("running rpmlint")?;
    // 64 for errors, 66 for a badness over the threshold.
    if !matches!(output.status.code(), Some(0 | 64 | 66)) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("rpmlint failed: {}", stderr.trim()));
    }
    let stdout = String::from_utf8_lossy(&output.stdout)
        .replace(&*dir.to_string_lossy(), &spec_dir.to_string_lossy());
    // rpmlint 1 gives the path of the spec, and rpmlint 2 its name.
    let path = path.to_string_lossy();
    let rest = |line: &str| {
        line.strip_prefix(&*path).or_else(|| line.strip_prefix(&*name)).and_then(finding)
    };
    Ok(stdout.lines().filter_map(rest).collect())
}

/// A finding of rpmlint's output, after the spec's name:
/// `[:<line>]: <level>: <check>[ <details>]`.
fn finding(rest: &str) -> Option<Finding> {
    let rest = rest.strip_prefix(':')?;
    let (line, rest) = match rest.split_once(": ") {
        Some((line, rest)) if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) => {
            (line.parse().ok(), rest)
        }
        _ => (None, rest.strip_prefix(' ')?),
    };
    let (level, rest) = rest.split_once(": ")?;
    if !matches!(level, "E" | "W" | "I") {
        return None;
    }
    let (check, details) = rest.split_once(' ').unwrap_or((rest, ""));
    let details = (!details.is_empty()).then(|| details.to_string()).into_iter().collect();
    Some(Finding { level: level.to_string(), check: check.to_string(), line, details })
}

/// The line, from 1, of a finding rpmlint gives without one, like
/// `specfile-error`, rpm's error parsing the spec: the one rpm gives, like
/// `line 12: Unknown tag`, or the one rpm quotes at the end, like the
/// changelog entry, without its `*`, of `bad date in %changelog: <entry>`.
fn quoted_line(details: &[String], lines: &[&str]) -> Option<u32> {
    let details = details.join(" ");
    let given = details.split("line ").skip(1).find_map(|rest| {
        let (n, _) = rest.split_once(": ")?;
        n.parse().ok()
    });
    given.or_else(|| {
        let quoted = |l: &&str| {
            let l = l.trim().trim_start_matches('*').trim_start();
            !l.is_empty() && details.ends_with(&format!(": {l}"))
        };
        lines.iter().position(quoted).map(|i| i as u32 + 1)
    })
}

/// A diagnostic covering the finding's whole line; a finding about the whole
/// spec has no line and goes on the first one.
fn diagnostic(finding: Finding, lines: &[&str], source: &str) -> Diagnostic {
    let line = finding
        .line
        .or_else(|| quoted_line(&finding.details, lines))
        .map_or(0, |n| n.saturating_sub(1));
    let end = lines.get(line as usize).map_or(0, |l| l.encode_utf16().count() as u32);
    let severity = match finding.level.as_str() {
        "E" => DiagnosticSeverity::ERROR,
        "W" => DiagnosticSeverity::WARNING,
        _ => DiagnosticSeverity::INFORMATION,
    };
    let message = std::iter::once(finding.check.as_str())
        .chain(finding.details.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    Diagnostic {
        range: Range::new(Position::new(line, 0), Position::new(line, end)),
        severity: Some(severity),
        code: Some(NumberOrString::String(finding.check)),
        source: Some(source.to_string()),
        message,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependencies_are_found_in_the_workspace_or_the_repositories() {
        let dir = std::env::temp_dir().join(format!("specls-deps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("packages"),
            "glibc\t2.41\tlibc\t\nbar\t1-1\tb\t\nfoo-gen\t1-1\tg\t\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("bar.spec"),
            "Name: bar\nVersion: 2\nRelease: 1%{?dist}\nProvides: bar-compat\n",
        )
        .unwrap();
        let repos = Arc::new(Mutex::new(crate::repos::Repos::new(Some(dir.join("packages")))));
        let mut dependencies = Dependencies::new(repos);
        dependencies.specs.insert(dir.join("bar.spec"));
        let text = "Name: foo\nRequires: glibc, bar-compat, baz, /bin/sh\n%package libs\nSummary: l\nRequires: foo-libs, %{name}-libs\nRecommends: qux\nRequires: bar = 1, bar = 2-1, bar >= 3, bar-compat = 9\nSuggests: glibc < 2\nRequires: foo-gen = 2\n";
        let uri = crate::links::file_uri(&dir.join("foo.spec")).unwrap();
        let mut parser = crate::document::tests::parser();
        let doc = Document::new(&mut parser, uri.clone(), 1, text.into()).unwrap();
        let open = HashMap::from([(uri.as_str().to_string(), (uri.clone(), 1, text.to_string()))]);
        let found: Vec<_> = dependencies
            .check(&doc, &mut parser, &open)
            .into_iter()
            .map(|d| (d.range.start.line, d.severity.unwrap(), d.message))
            .collect();
        assert_eq!(
            found,
            [
                (1, DiagnosticSeverity::ERROR, "package-not-found baz".to_string()),
                (5, DiagnosticSeverity::WARNING, "package-not-found qux".to_string()),
                (
                    6,
                    DiagnosticSeverity::ERROR,
                    "version-not-available bar >= 3: the workspace builds 2, the repositories have 1-1"
                        .to_string()
                ),
                (
                    7,
                    DiagnosticSeverity::WARNING,
                    "version-not-available glibc < 2: the repositories have 2.41".to_string()
                ),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn package_rpmlintrc_follows_those_beside_the_spec() {
        let dir = std::env::temp_dir().join(format!("specls-lint-{}", std::process::id()));
        let (pkg, lint) = (dir.join("base/foo"), dir.join("lint"));
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::create_dir_all(&lint).unwrap();
        for file in [pkg.join("b-rpmlintrc"), pkg.join("a.rpmlintrc"), lint.join("foo.rpmlintrc")] {
            std::fs::write(file, "").unwrap();
        }
        let spec = pkg.join("foo.spec");
        let config = Config {
            config: Some("/c".into()),
            rpmlintrc_dir: Some(lint.clone()),
            ..Default::default()
        };
        let r = |p: &Path| ["-r".into(), p.to_path_buf()];
        let beside = [r(&pkg.join("a.rpmlintrc")), r(&pkg.join("b-rpmlintrc"))];
        let expected: Vec<PathBuf> = ["--ignore-unused-rpmlintrc".into(), "-c".into(), "/c".into()]
            .into_iter()
            .chain(beside.iter().flatten().cloned())
            .chain(r(&lint.join("foo.rpmlintrc")))
            .collect();
        assert_eq!(config.args(&config.rpmlintrcs(&spec)), expected);
        // In one file for rpmlint.
        std::fs::write(pkg.join("a.rpmlintrc"), "setBadness('x', 0)\n addFilter(\"a\")").unwrap();
        std::fs::write(lint.join("foo.rpmlintrc"), "# why\naddFilter(\"foo\")\n").unwrap();
        assert_eq!(config.filters(&spec, &["addFilter"]), "addFilter(\"a\")\naddFilter(\"foo\")\n");
        // Without one, those beside the spec only.
        std::fs::remove_file(lint.join("foo.rpmlintrc")).unwrap();
        assert_eq!(config.args(&config.rpmlintrcs(&spec))[3..], beside.concat());
        // Without a directory of rpmlintrc files, those beside the spec, for
        // both linters.
        for linter in [Linter::Rpmlint, Linter::Rpmcrab] {
            let config = Config { linter, ..Default::default() };
            assert_eq!(config.args(&config.rpmlintrcs(&spec))[1..], beside.concat());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rpmlint_findings_are_read_from_its_output() {
        let f = |rest: &str| finding(rest).map(|f| (f.level, f.check, f.line, f.details));
        let s = |text: &str| text.to_string();
        assert_eq!(
            f(":14: W: unversioned-explicit-provides foo"),
            Some((s("W"), s("unversioned-explicit-provides"), Some(14), vec![s("foo")]))
        );
        assert_eq!(
            f(": W: no-%check-section"),
            Some((s("W"), s("no-%check-section"), None, vec![]))
        );
        assert_eq!(f(" 0 packages and 1 specfiles checked; 0 errors"), None);
        assert_eq!(f(".rpmlintrc: E: x"), None);
    }

    #[test]
    fn rpm_errors_are_on_their_line() {
        let spec =
            ["Name: foo", "Foo: bar", "%changelog", "* Web Jul 10 2026 A <a@b> - 1-1", "- x"];
        let line =
            |rest: &str| diagnostic(finding(rest).unwrap(), &spec, "rpmlint").range.start.line;
        assert_eq!(line(": E: specfile-error error: line 2: Unknown tag: Foo: bar"), 1);
        let date =
            ": E: specfile-error error: bad date in %changelog: Web Jul 10 2026 A <a@b> - 1-1";
        assert_eq!(line(date), 3);
        assert_eq!(line(": E: specfile-error error: %changelog not in descending order"), 0);
        assert_eq!(line(": W: no-%check-section"), 0);
    }
}
