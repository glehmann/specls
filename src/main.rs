//! specls: a language server for RPM spec files.
//!
//! Lints the open specs with rpmlint, or rpmcrab, as they are edited,
//! publishing their findings as diagnostics, and serves the editor features built on their
//! syntax tree.

mod actions;
mod alt;
mod check;
mod checks;
mod completion;
mod conditions;
mod container;
mod document;
mod duplicates;
mod evr;
mod expand;
mod hierarchy;
mod hints;
mod hover;
mod keywords;
mod leftovers;
mod licenses;
mod links;
mod lint;
mod macros;
mod options;
mod outline;
mod packages;
mod patches;
mod repos;
mod semantic;
mod shellcheck;
mod subpackages;
mod sysmacros;
mod typos;
mod warnings;
mod workspace;

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;

use anyhow::{Result, anyhow, bail};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument,
    Notification as _, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    CallHierarchyIncomingCalls, CallHierarchyOutgoingCalls, CallHierarchyPrepare,
    CodeActionRequest, Completion, DocumentHighlightRequest, DocumentLinkRequest,
    DocumentSymbolRequest, ExecuteCommand, FoldingRangeRequest, GotoDefinition, HoverRequest,
    InlayHintRequest, PrepareRenameRequest, References, RegisterCapability, Rename, Request as _,
    SelectionRangeRequest, SemanticTokensFullRequest, ShowDocument, SignatureHelpRequest,
    WorkspaceSymbolRequest,
};
use lsp_types::{
    CodeAction, CodeActionOrCommand, CodeActionProviderCapability, CompletionOptions,
    CompletionResponse, Diagnostic, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DocumentLinkOptions, DocumentSymbolResponse, ExecuteCommandOptions,
    FoldingRangeProviderCapability, GotoDefinitionResponse, Hover, HoverContents,
    HoverProviderCapability, Location, MarkupContent, MarkupKind, NumberOrString, OneOf, Position,
    PublishDiagnosticsParams, RenameOptions, ServerCapabilities, SignatureHelpOptions,
    TextDocumentSyncCapability, TextDocumentSyncKind, Uri,
};
use serde_json::Value;
use tree_sitter::Parser;
use tree_sitter_language::LanguageFn;

use document::Document;
use hover::Manual;
use lint::Job;
use packages::{Built, Packages};
use repos::Repos;
use sysmacros::SystemMacros;
use typos::Wrong;
use workspace::Workspace;

unsafe extern "C" {
    fn tree_sitter_rpmspec() -> *const ();
}

/// The rpmspec grammar, built from `grammar/`.
const RPMSPEC: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_rpmspec) };

const USAGE: &str = "usage: specls [OPTIONS]
       specls check [--strict] [--format text|rdjsonl] [OPTIONS] [PATH]...

specls serves an editor. specls check prints the findings of the specs PATH,
and of those in the directories PATH, by default the current one. It exits
with 1 when it finds an error, and with 2 when it can't check the specs.

options:      [--macro-cache DIR] [--spec-doc FILE]
              [--linter rpmlint|rpmcrab|none] [--rpmlint-config PATH]
              [--rpmlintrc-dir DIR] [--packages FILE] [--no-bump]
              [--no-shellcheck] [--no-checks] [--ignore CODE]...
              [--alt-linux auto|accept|reject] [--expand | --no-expand]
              [--container IMAGE] [--version]

  --macro-cache DIR  copy the rpm macro files go-to-definition points at
                     to DIR, at their full path: when specls runs in a
                     container, DIR is a directory shared with the host at
                     the same path, so the editor can open them
  --spec-doc FILE    rpm's spec manual (spec.md) for hover; by default, the
                     installed one, else the one of the closest version of
                     rpm, downloaded once from GitHub with curl
  --linter rpmlint|rpmcrab|none
                     the linter: by default, none outside a container, with
                     which no linter runs, and rpmlint in a container;
                     rpmlint and rpmcrab have rpm parse the specs, which
                     runs their shell and Lua code as they are typed
  --rpmlint-config PATH
                     an rpmlint configuration file or directory of them,
                     for the linter
  --rpmlintrc-dir DIR
                     a directory of the filters of each package, as
                     <package>.rpmlintrc, the package named after the
                     directory of its spec: the linter loads it after the
                     rpmlintrc files beside the spec, and the suppressed
                     findings go there
  --packages FILE    the packages of the repositories, to complete, describe
                     and check the dependencies, read again when it changes:
                     the output of dnf repoquery --queryformat, of
                     %{name}, %{evr}, %{summary} and %{provides}, the
                     first three each followed by a tab, and the last by
                     a line end; by default, those of the cache of dnf or
                     yum, which specls checks the dependencies with only
                     in a container
  --no-bump          offer no action bumping the release, for the tools that
                     bump it their way
  --no-shellcheck    don't check the scripts of the specs with shellcheck,
                     which they are by default, and which the container
                     installs with --container
  --no-checks        don't report the findings of specls's own checks, like
                     the undefined macros, but the syntax errors, the syntax
                     of ALT Linux and the inactive branches of the
                     conditionals
  --ignore CODE      don't report the findings of code CODE, whatever their
                     source, like unused-macro or SC2086
  --alt-linux auto|accept|reject
                     whether to accept what only the rpm of ALT Linux reads,
                     like %if_with and BuildRequires(pre), or to report it:
                     by default, specls accepts it on ALT Linux, and in the
                     specs whose release starts with alt, like alt1
  --expand, --no-expand
                     have rpm expand the macros, with rpmspec -P, on hover
                     and to show the spec as rpm sees it, which runs the
                     shell and Lua code of the spec, or not: by default, in
                     a container, and with a linter, as rpm runs the code of
                     the specs for it already
  --container IMAGE  run specls in a container of IMAGE, the distribution of
                     the specs, with podman, or else docker: specls builds an
                     image from it, with the linter, rpmspec, rpm's manual,
                     the packages of macros and the cache of its
                     repositories, at the first run, which a run in a
                     terminal does alone
  --strict           have specls check exit with 1 for a warning too
  --format text|rdjsonl
                     how specls check prints the findings: a line of text for
                     each, by default, or the JSON lines of reviewdog
  --version          print the version of specls and exit";

/// What a spec holds, for the requests on the whole workspace.
#[derive(Clone)]
struct Spec {
    packages: Packages,
    /// Its sections, macro definitions and packages.
    symbols: Vec<lsp_types::SymbolInformation>,
}

impl Spec {
    fn of(doc: &Document) -> Self {
        let packages = Packages::of(doc);
        let container = links::doc_path(doc)
            .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let mut symbols = outline::flat_symbols(doc, &container);
        #[allow(deprecated)]
        symbols.extend(packages.built.iter().map(|b| lsp_types::SymbolInformation {
            name: b.name.clone(),
            kind: lsp_types::SymbolKind::PACKAGE,
            tags: None,
            deprecated: None,
            location: Location::new(doc.uri.clone(), b.range),
            container_name: Some(container.clone()),
        }));
        Self { packages, symbols }
    }
}

/// What rpm expands a macro to, if it reaches its line, or why it failed.
type Expansion = Result<Option<String>, String>;

/// The advice to run specls in a container, for rpm's values.
const ADVICE: &str = "specls shows what rpm expands the macros to with `--expand`, which runs the code \
                      of the spec, or in a container of the distribution of the spec, with \
                      `--container IMAGE`.";

fn show_message(typ: lsp_types::MessageType, message: &str) -> Message {
    let params = lsp_types::ShowMessageParams { typ, message: message.into() };
    Notification::new(ShowMessage::METHOD.into(), params).into()
}

/// The latest diagnostics of a document, and the version of the document the
/// lint thread found them in, if it was open.
#[derive(Default)]
struct Latest {
    version: Option<i32>,
    diagnostics: Vec<Diagnostic>,
}

/// The latest diagnostics of each document, by URI.
type Diagnostics = Arc<Mutex<HashMap<String, Latest>>>;

/// Publish the diagnostics of a document, of a version, and keep them, as
/// those the lint thread found in that version when the last argument is
/// true.
type Publish = Arc<dyn Fn(Uri, Option<i32>, Vec<Diagnostic>, bool) + Send + Sync>;

#[derive(Default)]
struct Options {
    macro_cache: Option<PathBuf>,
    spec_doc: Option<PathBuf>,
    packages: Option<PathBuf>,
    /// Whether to offer the bump of the release.
    no_bump: bool,
    lint: lint::Config,
    /// The image of the container to run specls in.
    container: Option<String>,
    /// The codes of the diagnostics not to report.
    ignore: Vec<String>,
    /// Whether rpm expands the macros, as given.
    expand: Option<bool>,
    /// Whether rpm expands the macros, once the tools are found.
    expanding: bool,
}

#[cfg(unix)]
fn is_executable(file: &std::fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&file.permissions()) & 0o111 != 0
}

/// The suffix of its name tells it.
#[cfg(windows)]
fn is_executable(_: &std::fs::Metadata) -> bool {
    true
}

/// The message naming the tools of `options` not on the `PATH`, if any.
/// specls doesn't run a missing shellcheck, linter or rpmspec, and reports
/// rpm's parse warnings itself without the linter. rpm expands the macros by
/// default in a container, and with a linter, as rpm runs the code of the
/// specs for it already.
fn missing_tools(options: &mut Options) -> Option<String> {
    let installed = |name: &str| {
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| {
                std::fs::metadata(dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
                    .is_ok_and(|m| m.is_file() && is_executable(&m))
            })
        })
    };
    let config = &mut options.lint;
    let linter = (config.linter != lint::Linter::None).then_some(config.linter.name());
    let tools = ["rpm"].into_iter().chain(linter);
    let mut missing: Vec<&str> =
        tools.chain(config.shellcheck.then_some("shellcheck")).filter(|t| !installed(t)).collect();
    config.shellcheck &= !missing.contains(&"shellcheck");
    if missing.contains(&config.linter.name()) {
        config.linter = lint::Linter::None;
    }
    let linted = config.linter != lint::Linter::None;
    options.expanding = options.expand.unwrap_or(container::inside() || linted);
    if options.expanding && !installed("rpmspec") {
        missing.push("rpmspec");
        options.expanding = false;
    }
    let (last, rest) = missing.split_last()?;
    if !cfg!(target_os = "linux") {
        return Some(format!(
            "specls didn't find {}. To check the specs with the tools of their distribution, \
             run specls in a container of it, with `--container IMAGE`.",
            missing.join(", ")
        ));
    }
    Some(match rest {
        [] => format!("specls didn't find {last}: please install it."),
        _ => format!("specls didn't find {} and {last}: please install them.", rest.join(", ")),
    })
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!("specls: {e:#}");
        ExitCode::from(2)
    })
}

/// Drop the findings of the codes `ignore`, and those that an error of rpm repeats.
fn filter(diagnostics: &mut Vec<Diagnostic>, ignore: &[String]) {
    diagnostics
        .retain(|d| !matches!(&d.code, Some(NumberOrString::String(c)) if ignore.contains(c)));
    checks::prefer_rpm_errors(diagnostics);
}

fn run() -> Result<ExitCode> {
    let mut options = Options::default();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut args = argv.iter().peekable();
    // The specs and the directories to check, instead of serving an editor.
    let mut check = args.next_if(|arg| *arg == "check").map(|_| Vec::new());
    let mut strict = false;
    let mut format = check::Format::default();
    let mut linter = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().map(PathBuf::from).ok_or_else(|| anyhow!(USAGE));
        match arg.as_str() {
            "--macro-cache" => options.macro_cache = Some(value()?),
            "--spec-doc" => options.spec_doc = Some(value()?),
            "--packages" => options.packages = Some(value()?),
            "--no-bump" => options.no_bump = true,
            "--version" => {
                println!("specls {}", env!("CARGO_PKG_VERSION"));
                return Ok(ExitCode::SUCCESS);
            }
            "--strict" if check.is_some() => strict = true,
            "--format" if check.is_some() => {
                format = match value()?.to_str() {
                    Some("text") => check::Format::Text,
                    Some("rdjsonl") => check::Format::Rdjsonl,
                    _ => return Err(anyhow!(USAGE)),
                }
            }
            "--linter" => {
                linter = Some(match value()?.to_str() {
                    Some("rpmcrab") => lint::Linter::Rpmcrab,
                    Some("rpmlint") => lint::Linter::Rpmlint,
                    Some("none") => lint::Linter::None,
                    _ => return Err(anyhow!(USAGE)),
                })
            }
            // Not repeated, as rpmlint loads only the last one it is given.
            "--rpmlint-config" => {
                if options.lint.config.replace(value()?).is_some() {
                    bail!("--rpmlint-config is given twice: give a directory of the files instead");
                }
            }
            "--rpmlintrc-dir" => options.lint.rpmlintrc_dir = Some(value()?),
            "--no-shellcheck" => options.lint.shellcheck = false,
            "--no-checks" => options.lint.checks = false,
            "--alt-linux" => {
                options.lint.alt =
                    value()?.to_str().and_then(alt::Syntax::parse).ok_or_else(|| anyhow!(USAGE))?;
            }
            "--expand" => options.expand = Some(true),
            "--no-expand" => options.expand = Some(false),
            "--ignore" => options.ignore.push(value()?.to_string_lossy().into_owned()),
            "--container" => options.container = Some(value()?.to_string_lossy().into_owned()),
            // Passed by some clients for the stdio transport, the only one.
            "--stdio" => {}
            path if check.is_some() && !path.starts_with('-') => {
                check.get_or_insert_default().push(PathBuf::from(path));
            }
            _ => return Err(anyhow!(USAGE)),
        }
    }
    // rpmlint lints by default in a container, which protects the system
    // from the code of the specs, as --container runs specls in one.
    let contained = options.container.is_some() || container::inside();
    options.lint.linter =
        linter.unwrap_or(if contained { lint::Linter::Rpmlint } else { lint::Linter::None });
    if let Some(image) = &options.container {
        // All of them, as an editor may add one to those of the user.
        let mut args = Vec::new();
        let mut rest = argv.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--container" => _ = rest.next(),
                "--macro-cache" | "--spec-doc" | "--packages" | "--rpmlint-config"
                | "--rpmlintrc-dir" => {
                    args.push(arg.clone());
                    args.extend(rest.next().map(|path| container::inner(path.as_ref())));
                }
                "--linter" | "--ignore" | "--format" | "--alt-linux" => {
                    args.push(arg.clone());
                    args.extend(rest.next().cloned());
                }
                // The paths to check.
                arg if !arg.starts_with('-') => {}
                _ => args.push(arg.clone()),
            }
        }
        let mounts = [&options.spec_doc, &options.packages, &options.lint.rpmlintrc_dir]
            .into_iter()
            .flatten()
            .chain(&options.lint.config)
            .chain(&options.macro_cache)
            .cloned()
            .collect();
        let rpmlint = matches!(options.lint.linter, lint::Linter::Rpmlint);
        let shellcheck = options.lint.shellcheck;
        return match check {
            Some(paths) => container::check(image, args, &paths, mounts, rpmlint, shellcheck)
                .map(ExitCode::from),
            None => container::serve(image, args, mounts, rpmlint, shellcheck)
                .map(|()| ExitCode::SUCCESS),
        };
    }
    if let Some(paths) = check {
        let passed = check::run(&paths, strict, format, options)?;
        return Ok(if passed { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    let (connection, io_threads) = Connection::stdio();
    let mut params = connection.initialize(serde_json::to_value(capabilities())?)?;
    normalize(&mut params);
    let params: lsp_types::InitializeParams = serde_json::from_value(params)?;

    // In one message, as an editor may show only the last one.
    if let Some(message) = missing_tools(&mut options) {
        connection.sender.send(show_message(lsp_types::MessageType::WARNING, &message))?;
    }
    let (jobs, receiver) = mpsc::channel();
    let sender = connection.sender.clone();
    let diagnostics: Diagnostics = Arc::default();
    let latest = diagnostics.clone();
    let ignore = std::mem::take(&mut options.ignore);
    let publish: Publish = Arc::new(move |uri, version, mut diagnostics, linted| {
        filter(&mut diagnostics, &ignore);
        if let Ok(mut latest) = latest.lock() {
            let latest = latest.entry(uri.as_str().to_string()).or_default();
            if linted {
                latest.version = version;
            }
            latest.diagnostics = diagnostics.clone();
        }
        let params = PublishDiagnosticsParams { uri, diagnostics, version };
        let notification = Notification::new(PublishDiagnostics::METHOD.to_string(), params);
        let _ = sender.send(notification.into());
    });
    let lint_config = Arc::new(std::mem::take(&mut options.lint));
    let (config, lint_publish) = (lint_config.clone(), publish.clone());
    let lint_sender = connection.sender.clone();
    let repos = Arc::new(Mutex::new(Repos::new(options.packages.clone())));
    // The packages of the host may not be those of the distribution of the specs.
    let dependencies = (options.packages.is_some() || container::inside())
        .then(|| lint::Dependencies::new(repos.clone()));
    let linter = thread::spawn(move || {
        let publish = |uri, version, diagnostics| lint_publish(uri, version, diagnostics, true);
        lint::lint_loop(receiver, &config, dependencies, publish, |message| {
            let _ = lint_sender.send(show_message(lsp_types::MessageType::WARNING, message));
        })
    });
    // The specs of the workspace, as on disk, for its diagnostics.
    let workspace = Workspace::scan(&roots(&params), &lint_config);
    jobs.send(Job::Files { paths: workspace.specs(), changed: false })?;
    let watch = params.capabilities.workspace.as_ref().and_then(|w| w.did_change_watched_files);
    if watch.and_then(|w| w.dynamic_registration) == Some(true) {
        let options =
            lsp_types::DidChangeWatchedFilesRegistrationOptions { watchers: workspace.watchers() };
        let registration = lsp_types::Registration {
            id: "specls-watch".into(),
            method: DidChangeWatchedFiles::METHOD.into(),
            register_options: Some(serde_json::to_value(options)?),
        };
        let params = lsp_types::RegistrationParams { registrations: vec![registration] };
        let id = RequestId::from("specls-watch".to_string());
        connection
            .sender
            .send(Request::new(id, RegisterCapability::METHOD.into(), params).into())?;
    }
    let mut server =
        Server::new(jobs, options, repos, lint_config, diagnostics, workspace, publish)?;
    let sender = connection.sender.clone();
    server.client = Box::new(move |message| {
        let _ = sender.send(message);
    });
    let window = params.capabilities.window.as_ref();
    server.show_document = window.and_then(|w| w.show_document.as_ref()).is_some_and(|s| s.support);
    for message in &connection.receiver {
        match message {
            Message::Request(mut request) => {
                normalize(&mut request.params);
                if connection.handle_shutdown(&request)? {
                    break;
                }
                connection.sender.send(server.request(request).into())?;
            }
            Message::Notification(mut notification) => {
                normalize(&mut notification.params);
                if let Err(e) = server.notify(notification) {
                    eprintln!("specls: {e:#}");
                }
            }
            Message::Response(_) => {}
        }
    }
    drop(server);
    linter.join().map_err(|_| anyhow!("the lint thread panicked"))?;
    drop(connection);
    io_threads.join()?;
    Ok(ExitCode::SUCCESS)
}

/// Write the file URIs of a message of the editor as specls does, as it compares them: VS Code
/// encodes more characters, like `+`, and the `:` of the drives of Windows.
fn normalize(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match value {
                    Value::String(uri) if matches!(key.as_str(), "uri" | "rootUri") => {
                        let path = uri.parse().ok().and_then(|uri| links::uri_path(&uri));
                        if let Some(normal) = path.and_then(|path| links::file_uri(&path)) {
                            *uri = normal.as_str().into();
                        }
                    }
                    _ => normalize(value),
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(normalize),
        _ => {}
    }
}

/// The directories of the workspace: its folders, or its root.
fn roots(params: &lsp_types::InitializeParams) -> Vec<PathBuf> {
    #[allow(deprecated)]
    let uris: Vec<&Uri> = match &params.workspace_folders {
        Some(folders) if !folders.is_empty() => folders.iter().map(|f| &f.uri).collect(),
        _ => params.root_uri.iter().collect(),
    };
    uris.into_iter()
        .filter_map(|uri| url::Url::parse(uri.as_str()).ok()?.to_file_path().ok())
        .collect()
}

fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(
            TextDocumentSyncKind::INCREMENTAL,
        )),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(lsp_types::SelectionRangeProviderCapability::Simple(true)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        execute_command_provider: Some(ExecuteCommandOptions {
            commands: vec![actions::SUPPRESS.into(), actions::PREPROCESS.into()],
            ..Default::default()
        }),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec!["%".into(), "{".into(), "-".into()]),
            ..Default::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec![" ".into(), "-".into()]),
            ..Default::default()
        }),
        document_link_provider: Some(DocumentLinkOptions {
            resolve_provider: Some(false),
            work_done_progress_options: Default::default(),
        }),
        semantic_tokens_provider: Some(
            lsp_types::SemanticTokensServerCapabilities::SemanticTokensOptions(
                lsp_types::SemanticTokensOptions {
                    legend: semantic::legend(),
                    full: Some(lsp_types::SemanticTokensFullOptions::Bool(true)),
                    ..Default::default()
                },
            ),
        ),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        call_hierarchy_provider: Some(lsp_types::CallHierarchyServerCapability::Simple(true)),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        ..Default::default()
    }
}

struct Server {
    /// The open documents, keyed by the URI's text: `Uri` has interior
    /// mutability.
    docs: HashMap<String, Document>,
    parser: Parser,
    jobs: mpsc::Sender<Job>,
    macro_cache: Option<PathBuf>,
    /// Loaded on the first lookup of a macro the spec does not define.
    system_macros: Option<SystemMacros>,
    /// Set later when it is downloaded.
    manual: Arc<OnceLock<Manual>>,
    /// Whether to offer the bump of the release.
    bump: bool,
    /// The packages of the repositories, loaded on the first dependency,
    /// shared with the lint thread.
    repos: Arc<Mutex<Repos>>,
    lint_config: Arc<lint::Config>,
    /// The latest diagnostics of each document, kept by the lint thread.
    diagnostics: Diagnostics,
    /// The linter's explanation of each check, once asked for.
    explanations: HashMap<String, Option<String>>,
    workspace: Workspace,
    /// What the specs on disk hold, read once until they change.
    specs: HashMap<PathBuf, Spec>,
    publish: Publish,
    /// What rpm expands the macros to, by document, version, line and macro.
    expansions: HashMap<(String, i32, usize, String), Expansion>,
    /// Sends a message to the editor.
    client: Box<dyn Fn(Message)>,
    /// Whether the editor opens the documents specls asks it to.
    show_document: bool,
    /// Whether rpm expands the macros, and else whether to advise how.
    expand: bool,
    advise: bool,
}

/// rpm's manual, at `path` or installed. Without `path`, a thread downloads it when it is not
/// installed.
fn manual(path: Option<&Path>) -> Arc<OnceLock<Manual>> {
    let manual = Arc::new(OnceLock::new());
    if let Some(found) = Manual::load(path) {
        let _ = manual.set(found);
    } else if path.is_none() {
        let manual = manual.clone();
        thread::spawn(move || Manual::download().map(|found| manual.set(found)));
    }
    manual
}

impl Server {
    fn new(
        jobs: mpsc::Sender<Job>,
        options: Options,
        repos: Arc<Mutex<Repos>>,
        lint_config: Arc<lint::Config>,
        diagnostics: Diagnostics,
        workspace: Workspace,
        publish: Publish,
    ) -> Result<Self> {
        let mut parser = Parser::new();
        parser.set_language(&RPMSPEC.into())?;
        Ok(Self {
            docs: HashMap::new(),
            parser,
            jobs,
            macro_cache: options.macro_cache,
            system_macros: None,
            manual: manual(options.spec_doc.as_deref()),
            bump: !options.no_bump,
            repos,
            lint_config,
            diagnostics,
            explanations: HashMap::new(),
            workspace,
            specs: HashMap::new(),
            publish,
            expansions: HashMap::new(),
            client: Box::new(|_| {}),
            show_document: false,
            expand: options.expanding,
            advise: options.expand.is_none(),
        })
    }

    /// Whether the macro `name` takes arguments, as its definition has options, like `%name()`.
    fn is_parametric(&mut self, uri: &Uri, name: &str) -> Result<bool> {
        let mut texts = macros::definition_texts(self.doc(uri)?, name);
        if texts.is_empty() {
            let system = self.system_macros()?.definition_texts(name);
            texts.extend(system.into_iter().map(|(_, text)| text));
        }
        Ok(texts.iter().any(|text| text.contains(&format!("{name}("))))
    }

    /// Hover: the explanation of the diagnostics on the line, the patches the
    /// line names, then the manual for the keyword, the definition of the
    /// macro, or the package of the dependency, under the cursor.
    fn hover(&mut self, uri: &Uri, position: Position) -> Result<Option<Hover>> {
        let mut codes: Vec<String> = self
            .diagnostics
            .lock()
            .map_err(|_| anyhow!("the lint thread panicked"))?
            .get(uri.as_str())
            .into_iter()
            .flat_map(|latest| &latest.diagnostics)
            .filter(|d| d.range.start.line <= position.line && position.line <= d.range.end.line)
            .filter_map(|d| match &d.code {
                Some(lsp_types::NumberOrString::String(code)) => Some(code.clone()),
                _ => None,
            })
            .collect();
        codes.sort();
        codes.dedup();
        let mut parts = Vec::new();
        let config = self.lint_config.clone();
        for code in codes {
            let explanation =
                self.explanations.entry(code.clone()).or_insert_with(|| config.explain(&code).ok());
            if let Some(text) = explanation {
                parts.push(format!("**{code}** ({})\n\n{text}", config.linter.name()));
            }
        }

        let parametric = match macros::name_at(self.doc(uri)?, position) {
            Some(name) if self.expand => self.is_parametric(uri, &name)?,
            _ => false,
        };
        if let Some((text, line)) = expand::target(self.doc(uri)?, position, parametric) {
            parts.extend(self.rpm_value(uri, position, &text, line));
        }
        let doc = self.doc(uri)?;
        parts.extend(
            patches::at(doc, position).iter().filter_map(|(n, p)| patches::describe(*n, p)),
        );
        let mut range = None;
        if let Some((key, keyword)) = hover::keyword_at(doc, doc.offset(position)) {
            if let Some((text, version)) = hover::describe(self.manual.get(), &key) {
                parts.push(text);
                if let Some(version) = version {
                    parts.push(format!("*From the manual of rpm {version}.*"));
                }
                range = Some(keyword);
            }
        } else if let Some(name) = macros::name_at(doc, position) {
            if let Some(value) = hints::value(doc, &name) {
                parts.push(format!("`%{{{name}}}` = `{value}`"));
            }
            let mut local = macros::definition_texts(doc, &name);
            let tags = macros::tags(doc, position);
            local.extend(tags.iter().map(|r| doc.line(r.start.line as usize).to_string()));
            let code = |text: &str| format!("```spec\n{text}\n```");
            if local.is_empty() {
                for (path, text) in self.system_macros()?.definition_texts(&name) {
                    parts.push(format!("{}\n\n{}", code(&text), path.display()));
                }
            } else {
                parts.extend(local.iter().map(|text| code(text)));
            }
        } else if let Some((text, license)) = licenses::hover(doc, position) {
            parts.push(text);
            range = Some(license);
        } else if let Some((name, true)) =
            Packages::of(doc).at(position).map(|(name, required)| (name.to_string(), required))
        {
            // What the repositories have, for a package the workspace does not build.
            let ours = self.describe_built(&name);
            if ours.is_empty() {
                parts.extend(self.repos().available().describe(&name));
            }
            parts.extend(ours);
        }
        Ok((!parts.is_empty()).then(|| Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: parts.join("\n\n---\n\n"),
            }),
            range,
        }))
    }

    /// What the specs of the workspace hold: the open documents' text, else
    /// the specs on disk.
    fn workspace_specs(&mut self) -> Vec<Spec> {
        let open: HashMap<PathBuf, &Document> = self
            .docs
            .values()
            .filter(|d| !sysmacros::is_macro_file(d.uri.as_str()))
            .filter_map(|d| Some((links::doc_path(d)?, d)))
            .collect();
        let mut all: Vec<Spec> = open.values().map(|d| Spec::of(d)).collect();
        for spec in self.workspace.specs() {
            if open.contains_key(&spec) {
                continue;
            }
            if !self.specs.contains_key(&spec) {
                let doc = std::fs::read_to_string(&spec).ok().and_then(|text| {
                    Document::new(&mut self.parser, links::file_uri(&spec)?, 0, text).ok()
                });
                let Some(doc) = doc else { continue };
                self.specs.insert(spec.clone(), Spec::of(&doc));
            }
            all.extend(self.specs.get(&spec).cloned());
        }
        all
    }

    /// The packages of the specs of the workspace, sorted by spec.
    fn packages(&mut self) -> Vec<Packages> {
        let mut packages: Vec<Packages> =
            self.workspace_specs().into_iter().map(|s| s.packages).collect();
        packages.sort_by_key(|p| p.uri.as_str().to_string());
        packages
    }

    /// The names the workspace builds, sorted, each once: a package wins over
    /// the provides of the same name.
    fn built(&mut self) -> Vec<Built> {
        let mut built: Vec<Built> =
            self.workspace_specs().into_iter().flat_map(|s| s.packages.built).collect();
        built.sort_by_cached_key(|b| (b.name.clone(), !b.is_package(), b.package.name.clone()));
        built.dedup_by(|a, b| a.name == b.name);
        built
    }

    /// The fixes of `diagnostics` that change the name of a package or of a macro
    /// to a similar one.
    fn typos(&mut self, uri: &Uri, diagnostics: &[Diagnostic]) -> Result<Vec<CodeAction>> {
        let mut fixes = Vec::new();
        for diagnostic in diagnostics {
            match typos::wrong(self.doc(uri)?, diagnostic) {
                Some(Wrong::Package(name)) => {
                    let ours = self.built();
                    let mut repos = self.repos();
                    let names = ours.iter().map(|b| b.name.as_str());
                    let names = names.chain(repos.available().names());
                    fixes.extend(typos::fixes(self.doc(uri)?, diagnostic, &name, names));
                }
                Some(Wrong::Macro(name)) => {
                    let mut names = self.system_macros().map(|m| m.names()).unwrap_or_default();
                    let doc = self.doc(uri)?;
                    let defined = macros::occurrences(doc).into_iter().filter(|o| o.definition);
                    names.extend(defined.map(|o| o.name));
                    names.extend(links::TAG_MACROS.iter().map(|t| t.to_string()));
                    let names = names.iter().map(String::as_str);
                    fixes.extend(typos::fixes(doc, diagnostic, &name, names));
                }
                None => {}
            }
        }
        Ok(fixes)
    }

    /// What the packages of the workspace called `name`, or else those
    /// providing it, are, in Markdown.
    fn describe_built(&mut self, name: &str) -> Vec<String> {
        let mut found: Vec<(bool, String)> = Vec::new();
        for Spec { packages, .. } in self.workspace_specs() {
            let spec = links::uri_path(&packages.uri)
                .map(|path| self.workspace.relative(&path))
                .unwrap_or_default();
            let named = packages.built.iter().filter(|b| b.name == name);
            found.extend(named.map(|b| (b.is_package(), b.describe(&spec))));
        }
        if found.iter().any(|(package, _)| *package) {
            found.retain(|(package, _)| *package);
        }
        let mut texts: Vec<String> = found.into_iter().map(|(_, text)| text).collect();
        texts.sort();
        texts.dedup();
        texts
    }

    /// The locations of the package `name` in the workspace: where it is
    /// built, and with `required`, where it is depended on.
    fn package_locations(&mut self, name: &str, built: bool, required: bool) -> Vec<Location> {
        let mut locations = Vec::new();
        for Spec { packages, .. } in self.workspace_specs() {
            let built = packages.built.iter().filter(|b| built && b.name == name).map(|b| b.range);
            let required =
                packages.required.iter().filter(|r| required && r.name == name).map(|r| r.range);
            locations.extend(
                built.chain(required).map(|range| Location::new(packages.uri.clone(), range)),
            );
        }
        locations
    }

    /// What rpm expands `text` to, before the line `line` of the spec `uri`, in
    /// Markdown, unless it is the simple value of the macro at `position`, or
    /// else, out of a container, the advice to run in one.
    fn rpm_value(
        &mut self,
        uri: &Uri,
        position: Position,
        text: &str,
        line: usize,
    ) -> Option<String> {
        // The field, rather than doc(), for the borrow of the expansions.
        let doc = self.docs.get(uri.as_str())?;
        let simple = macros::name_at(doc, position).and_then(|n| hints::value(doc, &n));
        if !self.expand {
            return (simple.is_none() && self.advise).then(|| ADVICE.to_string());
        }
        let key = (uri.as_str().to_string(), doc.version, line, text.to_string());
        if self.expansions.len() > 100 {
            self.expansions.clear();
        }
        let value = self
            .expansions
            .entry(key)
            .or_insert_with(|| expand::value(doc, text, line).map_err(|e| format!("{e:#}")));
        // Outside a container, the system may not be the one of the spec.
        let rpm = if container::inside() { "rpm" } else { "rpm of this system" };
        match value {
            // The hover shows the simple value already.
            Ok(Some(value)) if simple.as_ref() == Some(value) => None,
            Ok(Some(value)) if value.contains('\n') => {
                Some(format!("{rpm} expands `{text}` to:\n\n```\n{value}\n```"))
            }
            Ok(Some(value)) if value.is_empty() => {
                Some(format!("{rpm} expands `{text}` to nothing"))
            }
            Ok(Some(value)) => Some(format!("{rpm} expands `{text}` to `{value}`")),
            Ok(None) => {
                Some(format!("{rpm} doesn't expand `{text}` here: the build skips this line"))
            }
            Err(e) => {
                eprintln!("specls: expanding {text}: {e}");
                None
            }
        }
    }

    /// Show the spec `uri` as rpm sees it: specls writes the output of
    /// `rpmspec -P` under the macro cache, which the editor sees, or under
    /// the cache of specls outside a container, read-only, for the editor
    /// to open it.
    fn show_preprocessed(&mut self, uri: &Uri) -> Result<()> {
        let doc = self.doc(uri)?;
        if !self.expand {
            (self.client)(show_message(lsp_types::MessageType::INFO, ADVICE));
            return Ok(());
        }
        // Outside a container, the editor sees the files specls writes.
        let cache = match &self.macro_cache {
            Some(cache) => cache.clone(),
            None if !container::inside() => container::cache_dir()?,
            None => return Err(anyhow!("specls needs --macro-cache to share the spec rpm sees")),
        };
        let path = links::doc_path(doc).ok_or_else(|| anyhow!("not a file"))?;
        let copy = sysmacros::under(&cache.join("preprocessed"), &path);
        let text = expand::preprocessed(doc)?;
        if let Some(dir) = copy.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if copy.exists() {
            std::fs::remove_file(&copy)?;
        }
        std::fs::write(&copy, text)?;
        sysmacros::protect(&copy)?;
        let uri =
            links::file_uri(&copy).ok_or_else(|| anyhow!("not a path: {}", copy.display()))?;
        if self.show_document {
            let params = lsp_types::ShowDocumentParams {
                uri,
                external: None,
                take_focus: Some(true),
                selection: None,
            };
            let id = RequestId::from(format!("specls-show-{}", copy.display()));
            (self.client)(Request::new(id, ShowDocument::METHOD.into(), params).into());
        } else {
            let message = format!("The spec as rpm sees it is in {}", copy.display());
            (self.client)(show_message(lsp_types::MessageType::INFO, &message));
        }
        Ok(())
    }

    /// The options of the parametric macro `name`: those of its definition in
    /// the spec `uri`, else of the macros rpm parses itself, like `%setup`,
    /// else of rpm's definition. `None` for a macro that takes no option.
    fn macro_options(&mut self, uri: &Uri, name: &str) -> Result<Option<Vec<options::Opt>>> {
        let local = macros::definition_texts(self.doc(uri)?, name);
        let spec = if local.is_empty() {
            match options::builtin_spec(name) {
                Some(spec) => Some(spec.to_string()),
                None => {
                    let system = self.system_macros().map(|m| m.definition_texts(name));
                    let texts: Vec<String> =
                        system.unwrap_or_default().into_iter().map(|(_, text)| text).collect();
                    options::definition_spec(name, &texts)
                }
            }
        } else {
            options::definition_spec(name, &local)
        };
        let documented = options::documented(self.manual.get(), name);
        Ok(spec.map(|spec| options::parse(&spec, &documented)))
    }

    /// The packages of the repositories, unless the lint thread panicked with them.
    fn repos(&self) -> std::sync::MutexGuard<'_, Repos> {
        self.repos.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn system_macros(&mut self) -> Result<&SystemMacros> {
        if self.system_macros.is_none() {
            self.system_macros = Some(SystemMacros::load(self.macro_cache.clone())?);
        }
        Ok(self.system_macros.as_ref().expect("just loaded"))
    }

    fn doc(&self, uri: &Uri) -> Result<&Document> {
        self.docs.get(uri.as_str()).ok_or_else(|| anyhow!("unknown document {}", uri.as_str()))
    }

    fn notify(&mut self, notification: Notification) -> Result<()> {
        // The lines that the changes of a document type.
        let mut typed: Vec<RangeInclusive<u32>> = Vec::new();
        let doc = match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let params: DidOpenTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let item = params.text_document;
                let doc = Document::new(&mut self.parser, item.uri, item.version, item.text)?;
                self.workspace.add(links::doc_path(&doc).unwrap_or_default());
                self.docs.entry(doc.uri.as_str().to_string()).insert_entry(doc).into_mut()
            }
            DidChangeTextDocument::METHOD => {
                let params: DidChangeTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let uri = params.text_document.uri;
                let doc = self
                    .docs
                    .get_mut(uri.as_str())
                    .ok_or_else(|| anyhow!("unknown document {}", uri.as_str()))?;
                typed.extend(params.content_changes.iter().filter_map(|change| {
                    let line = change.range?.start.line;
                    Some(line..=line + change.text.matches('\n').count() as u32)
                }));
                doc.apply(&mut self.parser, params.text_document.version, params.content_changes)?;
                doc
            }
            DidCloseTextDocument::METHOD => {
                let params: DidCloseTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let uri = params.text_document.uri;
                self.docs.remove(uri.as_str());
                if !sysmacros::is_macro_file(uri.as_str()) {
                    self.jobs.send(Job::Close(uri))?;
                }
                return Ok(());
            }
            DidChangeWatchedFiles::METHOD => {
                let params: lsp_types::DidChangeWatchedFilesParams =
                    serde_json::from_value(notification.params)?;
                let mut specs = Vec::new();
                for change in params.changes {
                    let Ok(path) = url::Url::parse(change.uri.as_str())?.to_file_path() else {
                        continue;
                    };
                    let deleted = change.typ == lsp_types::FileChangeType::DELETED;
                    self.specs.remove(&path);
                    specs.extend(self.workspace.affected(&path, deleted, &self.lint_config));
                }
                self.jobs.send(Job::Files { paths: specs, changed: true })?;
                return Ok(());
            }
            _ => return Ok(()),
        };
        // A macro file is no spec: there is nothing to lint.
        if sysmacros::is_macro_file(doc.uri.as_str()) {
            return Ok(());
        }
        // The syntax errors at once, with the linter's latest findings, when they change: as
        // of this version, as some editors, like Helix, drop the diagnostics of another one.
        let latest = self.diagnostics.lock().map_err(|_| anyhow!("the lint thread panicked"))?;
        let shown = latest.get(doc.uri.as_str()).map_or(&[][..], |latest| &latest.diagnostics);
        let shown_syntax: Vec<&Diagnostic> =
            shown.iter().filter(|d| checks::is_syntax(d)).collect();
        // But the new ones of the lines being typed, which may only be unfinished.
        let (held, syntax): (Vec<_>, Vec<_>) = checks::syntax(doc).into_iter().partition(|d| {
            let line = d.range.start.line;
            typed.iter().any(|lines| lines.contains(&line))
                && !shown_syntax.iter().any(|d| d.range.start.line == line)
        });
        let mut diagnostics: Vec<Diagnostic> =
            shown.iter().filter(|d| !checks::is_syntax(d)).cloned().chain(syntax).collect();
        checks::prefer_rpm_errors(&mut diagnostics);
        let changed =
            !diagnostics.iter().filter(|d| checks::is_syntax(d)).eq(shown_syntax.iter().copied());
        drop(latest);
        let (uri, version, text) = (doc.uri.clone(), doc.version, doc.text.clone());
        if changed {
            (self.publish)(uri.clone(), Some(version), diagnostics, false);
        }
        self.jobs.send(Job::Lint { uri, version, text, held })?;
        Ok(())
    }

    fn request(&mut self, request: Request) -> Response {
        let uri = request.params.pointer("/textDocument/uri").and_then(|u| u.as_str());
        if uri.is_some_and(sysmacros::is_macro_file) {
            return self.macro_file_request(request);
        }
        match request.method.as_str() {
            DocumentSymbolRequest::METHOD => {
                self.respond::<DocumentSymbolRequest>(request, |s, p| {
                    let doc = s.doc(&p.text_document.uri)?;
                    Ok(Some(DocumentSymbolResponse::Nested(outline::symbols(doc))))
                })
            }
            FoldingRangeRequest::METHOD => self.respond::<FoldingRangeRequest>(request, |s, p| {
                Ok(Some(outline::folding_ranges(s.doc(&p.text_document.uri)?)))
            }),
            SelectionRangeRequest::METHOD => {
                self.respond::<SelectionRangeRequest>(request, |s, p| {
                    Ok(Some(outline::selection_ranges(s.doc(&p.text_document.uri)?, &p.positions)))
                })
            }
            DocumentLinkRequest::METHOD => self.respond::<DocumentLinkRequest>(request, |s, p| {
                Ok(Some(links::links(s.doc(&p.text_document.uri)?)))
            }),
            CodeActionRequest::METHOD => self.respond::<CodeActionRequest>(request, |s, p| {
                let doc = s.doc(&p.text_document.uri)?;
                let rpmlintrc =
                    links::doc_path(doc).and_then(|p| s.lint_config.package_rpmlintrc(&p));
                let latest =
                    s.diagnostics.lock().map_err(|_| anyhow!("the lint thread panicked"))?;
                let current: Vec<Diagnostic> = latest
                    .get(doc.uri.as_str())
                    .filter(|latest| latest.version == Some(doc.version))
                    .map(|latest| latest.diagnostics.clone())
                    .unwrap_or_default();
                drop(latest);
                let mut found = actions::actions(
                    doc,
                    p.range,
                    &p.context.diagnostics,
                    rpmlintrc.as_deref(),
                    s.bump,
                    &current,
                );
                let typos = s.typos(&p.text_document.uri, &p.context.diagnostics)?;
                found.splice(0..0, typos.into_iter().map(CodeActionOrCommand::CodeAction));
                Ok(Some(found))
            }),
            ExecuteCommand::METHOD => self.respond::<ExecuteCommand>(request, |s, p| {
                if p.command == actions::PREPROCESS {
                    let uri = p.arguments.first().and_then(|u| u.as_str()?.parse().ok());
                    let uri = uri.ok_or_else(|| anyhow!("{} takes a spec's URI", p.command))?;
                    s.show_preprocessed(&uri)?;
                    return Ok(None);
                }
                let [path, filter] = p.arguments.as_slice() else {
                    return Err(anyhow!("{} takes a path and a filter", p.command));
                };
                let (Some(path), Some(filter)) = (path.as_str(), filter.as_str()) else {
                    return Err(anyhow!("{} takes a path and a filter", p.command));
                };
                if p.command != actions::SUPPRESS {
                    return Err(anyhow!("unknown command {}", p.command));
                }
                let path = std::path::Path::new(path);
                actions::add_filter(path, filter)?;
                // Without waiting for the editor to report the change, if it does.
                let paths = s.workspace.affected(path, false, &s.lint_config);
                s.jobs.send(Job::Files { paths, changed: true })?;
                Ok(None)
            }),
            InlayHintRequest::METHOD => self.respond::<InlayHintRequest>(request, |s, p| {
                Ok(Some(hints::hints(s.doc(&p.text_document.uri)?, p.range)))
            }),
            WorkspaceSymbolRequest::METHOD => {
                self.respond::<WorkspaceSymbolRequest>(request, |s, p| {
                    let query = p.query.to_lowercase();
                    let symbols = s
                        .workspace_specs()
                        .into_iter()
                        .flat_map(|spec| spec.symbols)
                        .filter(|symbol| symbol.name.to_lowercase().contains(&query))
                        .collect();
                    Ok(Some(lsp_types::WorkspaceSymbolResponse::Flat(symbols)))
                })
            }
            Completion::METHOD => self.respond::<Completion>(request, |s, p| {
                let p = p.text_document_position;
                if let Some(call) = options::call_at(s.doc(&p.text_document.uri)?, p.position)
                    && let Some(opts) = s.macro_options(&p.text_document.uri, &call.name)?
                {
                    let doc = s.doc(&p.text_document.uri)?;
                    let items = options::completions(doc, p.position, &call, &opts);
                    if !items.is_empty() {
                        return Ok(Some(CompletionResponse::Array(items)));
                    }
                }
                if let Some((range, typed)) =
                    completion::dependency_typed(s.doc(&p.text_document.uri)?, p.position)
                {
                    let ours = s.built();
                    let list = completion::packages(range, &typed, &ours, s.repos().available());
                    return Ok(Some(CompletionResponse::List(list)));
                }
                // rpm's macros, loaded before borrowing the document.
                if let Err(e) = s.system_macros() {
                    eprintln!("specls: loading rpm's macros: {e:#}");
                }
                let system = s.system_macros.as_ref();
                let doc = s.doc(&p.text_document.uri)?;
                let items = completion::complete(doc, p.position, s.manual.get(), || {
                    system.map(SystemMacros::names).unwrap_or_default()
                });
                Ok(Some(CompletionResponse::Array(items)))
            }),
            SignatureHelpRequest::METHOD => {
                self.respond::<SignatureHelpRequest>(request, |s, p| {
                    let p = p.text_document_position_params;
                    let Some(call) = options::call_at(s.doc(&p.text_document.uri)?, p.position)
                    else {
                        return Ok(None);
                    };
                    let opts = s.macro_options(&p.text_document.uri, &call.name)?;
                    Ok(opts.filter(|o| !o.is_empty()).map(|opts| options::signature(&call, &opts)))
                })
            }
            SemanticTokensFullRequest::METHOD => {
                self.respond::<SemanticTokensFullRequest>(request, |s, p| {
                    let data = semantic::tokens(s.doc(&p.text_document.uri)?);
                    Ok(Some(lsp_types::SemanticTokensResult::Tokens(lsp_types::SemanticTokens {
                        result_id: None,
                        data,
                    })))
                })
            }
            HoverRequest::METHOD => self.respond::<HoverRequest>(request, |s, p| {
                let p = p.text_document_position_params;
                s.hover(&p.text_document.uri, p.position)
            }),
            GotoDefinition::METHOD => self.respond::<GotoDefinition>(request, |s, p| {
                let p = p.text_document_position_params;
                let doc = s.doc(&p.text_document.uri)?;
                let mut locations = macros::definitions(doc, p.position);
                let macro_name = macros::name_at(doc, p.position);
                let dependency = Packages::of(doc)
                    .at(p.position)
                    .filter(|(_, required)| *required)
                    .map(|(name, _)| name.to_string());
                let uri = &p.text_document.uri;
                let tags: Vec<Location> = macros::tags(doc, p.position)
                    .into_iter()
                    .map(|range| Location::new(uri.clone(), range))
                    .collect();
                // A dependency, to the spec building it.
                if locations.is_empty()
                    && let Some(name) = dependency
                {
                    locations = s.package_locations(&name, true, false);
                }
                // A macro rpm defines from a tag, like %{version} or %{SOURCE1}.
                if locations.is_empty() {
                    locations = tags;
                }
                // A macro the spec does not define comes from rpm's files.
                if locations.is_empty()
                    && let Some(name) = macro_name
                {
                    locations = s.system_macros()?.definitions(&name)?;
                }
                Ok(Some(GotoDefinitionResponse::Array(locations)))
            }),
            References::METHOD => self.respond::<References>(request, |s, p| {
                let doc = s.doc(&p.text_document_position.text_document.uri)?;
                let position = p.text_document_position.position;
                let declaration = p.context.include_declaration;
                // A package name, but on a macro in it: its dependents in the workspace.
                if macros::name_at(doc, position).is_none()
                    && let Some((name, _)) = Packages::of(doc).at(position)
                {
                    let name = name.to_string();
                    return Ok(Some(s.package_locations(&name, declaration, true)));
                }
                Ok(Some(macros::references(doc, position, declaration)))
            }),
            CallHierarchyPrepare::METHOD => {
                self.respond::<CallHierarchyPrepare>(request, |s, p| {
                    let p = p.text_document_position_params;
                    Ok(Some(hierarchy::prepare(&s.packages(), &p.text_document.uri, p.position)))
                })
            }
            CallHierarchyIncomingCalls::METHOD => self
                .respond::<CallHierarchyIncomingCalls>(request, |s, p| {
                    Ok(Some(hierarchy::incoming(&s.packages(), &p.item)))
                }),
            CallHierarchyOutgoingCalls::METHOD => self
                .respond::<CallHierarchyOutgoingCalls>(request, |s, p| {
                    Ok(Some(hierarchy::outgoing(&s.packages(), &p.item)))
                }),
            DocumentHighlightRequest::METHOD => {
                self.respond::<DocumentHighlightRequest>(request, |s, p| {
                    let p = p.text_document_position_params;
                    Ok(Some(macros::highlights(s.doc(&p.text_document.uri)?, p.position)))
                })
            }
            PrepareRenameRequest::METHOD => {
                self.respond::<PrepareRenameRequest>(request, |s, p| {
                    let doc = s.doc(&p.text_document.uri)?;
                    Ok(macros::prepare_rename(doc, p.position)
                        .or_else(|| subpackages::prepare_rename(doc, p.position)))
                })
            }
            Rename::METHOD => self.respond::<Rename>(request, |s, p| {
                let p_pos = p.text_document_position;
                let doc = s.doc(&p_pos.text_document.uri)?;
                match macros::prepare_rename(doc, p_pos.position) {
                    Some(_) => macros::rename(doc, p_pos.position, &p.new_name),
                    None => subpackages::rename(doc, p_pos.position, &p.new_name),
                }
            }),
            method => Response::new_err(
                request.id,
                ErrorCode::MethodNotFound as i32,
                format!("unsupported request: {method}"),
            ),
        }
    }

    /// The requests on one of rpm's macro files: its outline, and the definitions of its macros,
    /// in rpm's files, else in the file itself. The other requests have no answer.
    fn macro_file_request(&mut self, request: Request) -> Response {
        match request.method.as_str() {
            SemanticTokensFullRequest::METHOD => {
                self.respond::<SemanticTokensFullRequest>(request, |s, p| {
                    let data = semantic::macro_file_tokens(s.doc(&p.text_document.uri)?);
                    Ok(Some(lsp_types::SemanticTokensResult::Tokens(lsp_types::SemanticTokens {
                        result_id: None,
                        data,
                    })))
                })
            }
            DocumentSymbolRequest::METHOD => {
                self.respond::<DocumentSymbolRequest>(request, |s, p| {
                    let symbols = sysmacros::symbols(s.doc(&p.text_document.uri)?);
                    Ok(Some(DocumentSymbolResponse::Nested(symbols)))
                })
            }
            GotoDefinition::METHOD => self.respond::<GotoDefinition>(request, |s, p| {
                let p = p.text_document_position_params;
                let doc = s.doc(&p.text_document.uri)?;
                let Some(name) = sysmacros::name_at(doc, p.position) else { return Ok(None) };
                let local: Vec<Location> = sysmacros::local_definitions(doc, &name)
                    .into_iter()
                    .map(|(line, _)| {
                        let start = Position::new(line, 0);
                        Location::new(doc.uri.clone(), lsp_types::Range::new(start, start))
                    })
                    .collect();
                let system = s.system_macros()?.definitions(&name)?;
                let locations = if system.is_empty() { local } else { system };
                Ok(Some(GotoDefinitionResponse::Array(locations)))
            }),
            HoverRequest::METHOD => self.respond::<HoverRequest>(request, |s, p| {
                let p = p.text_document_position_params;
                let doc = s.doc(&p.text_document.uri)?;
                let Some(name) = sysmacros::name_at(doc, p.position) else { return Ok(None) };
                let path = links::doc_path(doc).unwrap_or_default();
                let local: Vec<_> = sysmacros::local_definitions(doc, &name)
                    .into_iter()
                    .map(|(_, text)| (path.clone(), text))
                    .collect();
                let mut texts = s.system_macros()?.definition_texts(&name);
                if texts.is_empty() {
                    texts = local;
                }
                let parts: Vec<String> = texts
                    .iter()
                    .map(|(path, text)| format!("```spec\n{text}\n```\n\n{}", path.display()))
                    .collect();
                Ok((!parts.is_empty()).then(|| Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: parts.join("\n\n---\n\n"),
                    }),
                    range: None,
                }))
            }),
            _ => Response::new_ok(request.id, serde_json::Value::Null),
        }
    }

    fn respond<R: lsp_types::request::Request>(
        &mut self,
        request: Request,
        handle: impl FnOnce(&mut Self, R::Params) -> Result<R::Result>,
    ) -> Response {
        let params = match serde_json::from_value(request.params) {
            Ok(params) => params,
            Err(e) => {
                return Response::new_err(
                    request.id,
                    ErrorCode::InvalidParams as i32,
                    e.to_string(),
                );
            }
        };
        match handle(self, params) {
            Ok(result) => Response::new_ok(request.id, result),
            Err(e) => {
                Response::new_err(request.id, ErrorCode::InternalError as i32, format!("{e:#}"))
            }
        }
    }
}
