//! The definitions of the macros rpm itself provides, in its macro files.
//!
//! rpm is asked for its macro path, so the macros are those of the system
//! specls runs in: the host, or a container of the target distribution. A
//! container's files are not visible to the editor on the host, so with a
//! cache directory, shared with the host at the same path, the files are
//! copied there and the locations point at the copies.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use lsp_types::{DocumentSymbol, Location, Position, Range, SymbolKind, Uri};

use crate::document::Document;

pub struct SystemMacros {
    /// Macro name → the files and 0-based lines defining it, in rpm's order.
    index: HashMap<String, Vec<(PathBuf, u32)>>,
    cache: Option<PathBuf>,
}

impl SystemMacros {
    pub fn load(cache: Option<PathBuf>) -> Result<Self> {
        let mut index: HashMap<String, Vec<(PathBuf, u32)>> = HashMap::new();
        for path in macro_files()? {
            let Ok(text) = fs::read_to_string(&path) else { continue };
            for (name, line) in definitions(&text) {
                index.entry(name).or_default().push((path.clone(), line));
            }
        }
        Ok(Self { index, cache })
    }

    pub fn names(&self) -> Vec<String> {
        self.index.keys().cloned().collect()
    }

    /// The definitions of `name`, as written in rpm's files, with the files.
    pub fn definition_texts(&self, name: &str) -> Vec<(PathBuf, String)> {
        let Some(defs) = self.index.get(name) else { return Vec::new() };
        defs.iter()
            .filter_map(|(path, line)| {
                let text = fs::read_to_string(path).ok()?;
                Some((path.clone(), block(&text, *line as usize)))
            })
            .collect()
    }

    pub fn definitions(&self, name: &str) -> Result<Vec<Location>> {
        let Some(defs) = self.index.get(name) else { return Ok(Vec::new()) };
        defs.iter()
            .map(|(path, line)| {
                let path = match &self.cache {
                    Some(cache) => cached_copy(cache, path)?,
                    None => path.clone(),
                };
                let uri = url::Url::from_file_path(&path)
                    .map_err(|()| anyhow!("not an absolute path: {}", path.display()))?;
                let uri: Uri = uri.as_str().parse()?;
                let start = Position::new(*line, 0);
                Ok(Location::new(uri, Range::new(start, start)))
            })
            .collect()
    }
}

/// rpm's macro files, from the macro path `rpm --showrc` reports, with its
/// macros (like `%{_target}`) expanded and its globs resolved.
fn macro_files() -> Result<Vec<PathBuf>> {
    let showrc = rpm(&["--showrc"])?;
    let path = showrc
        .lines()
        .find_map(|l| l.strip_prefix("Macro path: "))
        .ok_or_else(|| anyhow!("rpm --showrc reports no macro path"))?;
    let path = rpm(&["--eval", path])?;
    let mut files = Vec::new();
    for pattern in path.trim().split(':').filter(|p| !p.is_empty()) {
        let mut matches: Vec<PathBuf> = glob::glob(pattern)?.filter_map(Result::ok).collect();
        matches.sort();
        files.extend(matches.into_iter().filter(|p| p.is_file()));
    }
    Ok(files)
}

/// What rpm knows of the macros.
#[derive(Default)]
pub struct Rpm {
    /// All the macros rpm defines, from the macro table of `rpm --showrc`:
    /// those of its files, its builtins, like `%{expand:}`, and those it
    /// defines when it starts, like `%{optflags}`. See `showrc_macros` for
    /// their values.
    pub macros: HashMap<String, Option<String>>,
    /// The words of the macro table and of rpm's Lua modules, which hold the
    /// names of the macros that rpm's macros read, like `%{forgeurl}`.
    pub words: HashSet<String>,
}

impl Rpm {
    pub fn load() -> Result<Self> {
        let showrc = rpm(&["--showrc"])?;
        let lua_dir = rpm(&["--eval", "%{_rpmluadir}"])?;
        let modules = glob::glob(&format!("{}/**/*.lua", lua_dir.trim()))?
            .filter_map(|path| fs::read_to_string(path.ok()?).ok());
        let mut words = HashSet::new();
        for text in modules.chain([showrc.clone()]) {
            let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
            words.extend(text.split(|c| !is_word(c)).filter(|w| !w.is_empty()).map(str::to_string));
        }
        Ok(Self { macros: showrc_macros(&showrc), words })
    }
}

/// The macros of the macro table of `rpm --showrc`, its lines like
/// `-13: _bindir\t%{_exec_prefix}/bin`, `-20: expand\t<builtin>` or
/// `-13: py_setup(n:)\t…`, but the lines continuing a value. Their values
/// are as written, unexpanded: none for the builtins, the parametric macros
/// and the values on several lines.
fn showrc_macros(showrc: &str) -> HashMap<String, Option<String>> {
    let mut macros = HashMap::new();
    let mut continued = false;
    for line in showrc.lines() {
        let continues = continued;
        continued = line.ends_with('\\');
        let Some((level, rest)) = line.split_once([':', '=']).filter(|_| !continues) else {
            continue;
        };
        let Some(rest) = rest.strip_prefix(' ').filter(|_| level.trim().parse::<i32>().is_ok())
        else {
            continue;
        };
        let (name, after) = rest.split_at(rest.find(['\t', ' ', '(']).unwrap_or(rest.len()));
        if !name.is_empty() {
            let value = after.strip_prefix('\t').filter(|v| !continued && *v != "<builtin>");
            macros.insert(name.to_string(), value.map(str::to_string));
        }
    }
    macros
}

fn rpm(args: &[&str]) -> Result<String> {
    let output = Command::new("rpm").args(args).output().context("running rpm")?;
    if !output.status.success() {
        bail!("rpm {}: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The macros a macro file defines, with their 0-based lines: a line starting
/// with `%name`, followed by blanks or parametric options, that does not
/// continue the previous line.
pub fn definitions(text: &str) -> Vec<(String, u32)> {
    let mut found = Vec::new();
    let mut continued = false;
    for (i, line) in text.lines().enumerate() {
        let continues = continued;
        continued = line.ends_with('\\');
        if continues {
            continue;
        }
        let Some(rest) = line.trim_start().strip_prefix('%') else { continue };
        let end = rest.find(|c: char| !is_name_char(c)).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        if !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && after.starts_with([' ', '\t', '('])
        {
            found.push((name.to_string(), i as u32));
        }
    }
    found
}

/// Whether the document at `uri` is one of rpm's macro files, by its name: `macros`, `macros.*` or
/// `.rpmmacros`. specls reads them line by line, as they are no specs.
pub fn is_macro_file(uri: &str) -> bool {
    let name = uri.rsplit('/').next().unwrap_or_default();
    name == "macros"
        || name == ".rpmmacros"
        || name.starts_with("macros.") && !name.ends_with(".spec")
}

/// The name of the macro at `position` in a macro file: the `name` of `%name`, `%{name}`,
/// `%{?name:…}` or `%{!?name}`, defined or used.
pub fn name_at(doc: &Document, position: Position) -> Option<String> {
    let line = doc.line(position.line as usize);
    let column = doc.offset(position) - doc.offset(Position::new(position.line, 0));
    let mut from = 0;
    while let Some(found) = line[from..].find('%') {
        let percent = from + found;
        let rest = &line[percent + 1..];
        // %% is an escaped %.
        if let Some(after) = rest.strip_prefix('%') {
            from = line.len() - after.len();
            continue;
        }
        let after = rest.strip_prefix('{').unwrap_or(rest).trim_start_matches(['!', '?']);
        let start = line.len() - after.len();
        let end = start + after.find(|c: char| !is_name_char(c)).unwrap_or(after.len());
        if start < end && (percent..=end).contains(&column) {
            return Some(line[start..end].to_string());
        }
        from = start;
    }
    None
}

/// The definitions of `name` in a macro file.
pub fn local_definitions(doc: &Document, name: &str) -> Vec<(u32, String)> {
    definitions(&doc.text)
        .into_iter()
        .filter(|(n, _)| n == name)
        .map(|(_, line)| (line, block(&doc.text, line as usize)))
        .collect()
}

/// The macros a macro file defines, for its outline.
pub fn symbols(doc: &Document) -> Vec<DocumentSymbol> {
    definitions(&doc.text)
        .into_iter()
        .map(|(name, line)| {
            let at =
                doc.offset(Position::new(line, 0)) + doc.line(line as usize).find('%').unwrap_or(0);
            let name_end = at + 1 + name.len();
            let last =
                line + block(&doc.text, line as usize).lines().count().saturating_sub(1) as u32;
            let parametric = doc.text[name_end..].starts_with('(');
            #[allow(deprecated)]
            DocumentSymbol {
                name: format!("%{name}"),
                detail: None,
                kind: if parametric { SymbolKind::FUNCTION } else { SymbolKind::CONSTANT },
                tags: None,
                deprecated: None,
                range: doc.range(at..doc.offset(Position::new(last, u32::MAX))),
                selection_range: doc.range(at..name_end),
                children: None,
            }
        })
        .collect()
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The macro definition starting at 0-based `line`, with its continuation
/// lines, up to 20 lines.
pub fn block(text: &str, line: usize) -> String {
    let mut lines = Vec::new();
    for l in text.lines().skip(line).take(20) {
        lines.push(l);
        if !l.ends_with('\\') {
            break;
        }
    }
    lines.join("\n")
}

/// A read-only copy of `path` under `cache`, at its full path, refreshed when
/// the original changed.
fn cached_copy(cache: &Path, path: &Path) -> Result<PathBuf> {
    let copy = under(cache, path);
    let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    if modified(&copy).is_none() || modified(&copy) < modified(path) {
        if let Some(dir) = copy.parent() {
            fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        // It is read-only.
        if copy.exists() {
            fs::remove_file(&copy).with_context(|| format!("replacing {}", copy.display()))?;
        }
        fs::copy(path, &copy)
            .with_context(|| format!("copying {} to {}", path.display(), copy.display()))?;
        protect(&copy)?;
    }
    Ok(copy)
}

/// The full path of `path` under `dir`, without the drive of Windows, `C:`, or `/C:` in a
/// container: `join()` would give `path` itself for it, and no directory has such a name.
pub fn under(dir: &Path, path: &Path) -> PathBuf {
    let names = path.components().filter_map(|c| match c {
        Component::Normal(name) if !name.to_string_lossy().ends_with(':') => Some(name),
        _ => None,
    });
    dir.join(names.collect::<PathBuf>())
}

/// Make the file at `path` read-only.
pub fn protect(path: &Path) -> Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    Ok(fs::set_permissions(path, permissions)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_skip_continuations_and_comments() {
        let text = "\
# %not_a_definition here
%_bindir\t\t%{_exec_prefix}/bin
%cmake \\
  %cmake_build \\
  more
%py_setup(n:) setup.py
  %indented value
%{expand:%%dont}
%1 positional
";
        let names: Vec<_> = definitions(text).into_iter().collect();
        assert_eq!(
            names,
            [
                ("_bindir".to_string(), 1),
                ("cmake".to_string(), 2),
                ("py_setup".to_string(), 5),
                ("indented".to_string(), 6),
            ]
        );
    }

    #[test]
    fn showrc_macros_are_those_of_the_macro_table() {
        let showrc = "\
build arch            : x86_64
optflags              : -O2 -g
========================
-20: expand\t<builtin>
-13= _bindir\t%{_exec_prefix}/bin
-13: py_setup(n:)\t%{expand:\\
  1: not a macro\\
  RPM_EC=$?
-11: optflags\t-O2
  0: global\tlevel zero
======================== 4 active 0 empty
";
        let macros = showrc_macros(showrc);
        let mut names: Vec<&String> = macros.keys().collect();
        names.sort();
        assert_eq!(names, ["_bindir", "expand", "global", "optflags", "py_setup"]);
        assert_eq!(macros["_bindir"].as_deref(), Some("%{_exec_prefix}/bin"));
        assert_eq!(macros["optflags"].as_deref(), Some("-O2"));
        assert_eq!((&macros["expand"], &macros["py_setup"]), (&None, &None));
    }

    #[test]
    fn macro_files_are_named_macros() {
        for uri in ["file:///usr/lib/rpm/macros", "file:///usr/lib/rpm/macros.d/macros.python3"] {
            assert!(is_macro_file(uri), "{uri}");
        }
        assert!(is_macro_file("file:///home/me/.rpmmacros"));
        assert!(!is_macro_file("file:///src/macros.spec"));
        assert!(!is_macro_file("file:///src/samba.spec"));
    }

    #[test]
    fn macro_files_have_names_and_symbols() {
        let doc = crate::document::tests::doc(
            "%_libdir\t%{_exec_prefix}/%{_lib}\n%py_setup(n:) %{?_x:%%y} %!?z \\\n  %{expand:a}\n",
        );
        let name = |line, character| name_at(&doc, Position::new(line, character));
        assert_eq!(name(0, 0).as_deref(), Some("_libdir"));
        assert_eq!(name(0, 13).as_deref(), Some("_exec_prefix"));
        assert_eq!(name(0, 27).as_deref(), Some("_lib"));
        assert_eq!(name(0, 24), None);
        assert_eq!(name(1, 17).as_deref(), Some("_x"));
        assert_eq!(name(1, 21), None);
        assert_eq!(name(1, 28).as_deref(), Some("z"));
        assert_eq!(name(2, 5).as_deref(), Some("expand"));
        let symbols: Vec<_> = symbols(&doc)
            .into_iter()
            .map(|s| (s.name, s.kind, s.selection_range.start.character, s.range.end.line))
            .collect();
        assert_eq!(
            symbols,
            [
                ("%_libdir".into(), SymbolKind::CONSTANT, 0, 0),
                ("%py_setup".into(), SymbolKind::FUNCTION, 0, 2),
            ]
        );
        assert_eq!(local_definitions(&doc, "_libdir"), [(0, doc.line(0).to_string())]);
    }

    #[test]
    fn block_follows_continuations() {
        let text = "%a 1\n%cmake \\\n  -DX=1 \\\n  -DY=2\n%b 2\n";
        assert_eq!(block(text, 0), "%a 1");
        assert_eq!(block(text, 1), "%cmake \\\n  -DX=1 \\\n  -DY=2");
    }

    #[test]
    fn the_copies_never_leave_their_directory() {
        let dir = Path::new("cache");
        assert_eq!(under(dir, Path::new("/a/foo.spec")), dir.join("a/foo.spec"));
        assert_eq!(under(dir, Path::new("/c:/a/foo.spec")), dir.join("a/foo.spec"));
        #[cfg(windows)]
        assert_eq!(under(dir, Path::new(r"C:\a\foo.spec")), dir.join("a/foo.spec"));
    }

    #[test]
    fn cached_copies_are_read_only_and_refreshed() {
        let dir = std::env::temp_dir().join(format!("specls-test-{}", std::process::id()));
        let source = dir.join("src/macros.test");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "%a 1\n").unwrap();
        let cache = dir.join("cache");
        let copy = cached_copy(&cache, &source).unwrap();
        assert!(copy.starts_with(&cache) && copy.ends_with("src/macros.test"));
        assert_eq!(fs::read_to_string(&copy).unwrap(), "%a 1\n");
        assert!(fs::metadata(&copy).unwrap().permissions().readonly());
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&source, "%a 2\n").unwrap();
        assert_eq!(fs::read_to_string(cached_copy(&cache, &source).unwrap()).unwrap(), "%a 2\n");
        fs::remove_dir_all(&dir).unwrap();
    }
}
