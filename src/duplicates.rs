//! The duplicates of a spec: the dependencies a tag repeats, which rpm merges
//! silently, and the files a `%files` lists twice, of which rpmbuild warns
//! at the end of the build, with the locales a `%lang` repeats.

use std::collections::HashMap;
use std::path::Path;

use glob::{MatchOptions, Pattern};
use lsp_types::{Diagnostic, Range};
use tree_sitter::Node;

use crate::checks::warning;
use crate::document::Document;
use crate::links;
use crate::sysmacros::Rpm;

pub const DEPENDENCY: &str = "duplicate-dependency";
pub const FILE: &str = "file-listed-twice";
pub const LOCALE: &str = "duplicate-locale";

/// The tags of dependencies, in lowercase: the grammar reads the
/// architectures of `BuildArch` and the like as dependencies too.
const DEPENDENCY_TAGS: &[&str] = &[
    "requires",
    "provides",
    "conflicts",
    "obsoletes",
    "recommends",
    "suggests",
    "supplements",
    "enhances",
    "orderwithrequires",
    "prereq",
    "buildrequires",
    "buildconflicts",
    "buildprereq",
];

/// The duplicates of `doc`, its file paths expanded with its simple macros
/// and the one-line macros of `rpm`.
pub fn diagnostics(doc: &Document, rpm: &Rpm) -> Vec<Diagnostic> {
    let mut values: HashMap<String, String> = rpm
        .macros
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), value.clone()?)))
        .collect();
    values.extend(links::macro_values(doc));
    let mut found = Vec::new();
    // By tag and value, those of the build being for all the packages.
    let mut dependencies: HashMap<(Option<usize>, String, String), Vec<Node>> = HashMap::new();
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        let node = cursor.node();
        if visit && node.kind() == "dependency_tag" {
            let tag: String = doc.node_text(node).split_whitespace().collect();
            let tag = tag.trim_end_matches(':').to_lowercase();
            let build = tag.starts_with("build");
            let package = ancestor(node, "package").filter(|_| !build);
            let parent = node.parent().unwrap_or(node);
            let mut values = parent.walk();
            let values = parent.children_by_field_name("value", &mut values).filter(Node::is_named);
            let name = tag.split('(').next().unwrap_or_default();
            for value in values.filter(|_| DEPENDENCY_TAGS.contains(&name)) {
                let text = doc.node_text(value).split_whitespace().collect::<Vec<_>>().join(" ");
                let key = (package.map(|p| p.id()), tag.clone(), text);
                dependencies.entry(key).or_default().push(value);
            }
        }
        if visit && node.kind() == "files" {
            found.extend(files(doc, node, &values));
        }
        if visit && node.kind() != "files" && cursor.goto_first_child() {
            continue;
        }
        if cursor.goto_next_sibling() {
            visit = true;
        } else if cursor.goto_parent() {
            visit = false;
        } else {
            break;
        }
    }
    for nodes in dependencies.values() {
        for (i, &node) in nodes.iter().enumerate() {
            let first = nodes[..i].iter().find(|&&first| always_with(first, node));
            if let Some(first) = first {
                let line = first.start_position().row + 1;
                let details = format!("{} (line {line})", doc.node_text(node).trim());
                found.push(warning(doc.range(node.byte_range()), DEPENDENCY, &details));
            }
        }
    }
    found.sort_by_key(|d| d.range.start);
    found
}

fn ancestor<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    std::iter::successors(node.parent(), Node::parent).find(|n| n.kind() == kind)
}

/// The branches of the conditionals around `node`, from the innermost: the
/// `%if` holds its `%else` and `%elif` parts, which are other branches, like
/// `else_clause` or `files_else_clause`.
fn branches(node: Node) -> impl Iterator<Item = usize> {
    let clause = |n: Node| n.kind().ends_with("_clause");
    let mut child = node;
    std::iter::successors(node.parent(), Node::parent).filter_map(move |n| {
        let from_clause = clause(child);
        child = n;
        let conditional = n.kind().starts_with("if") && n.kind().ends_with("_statement");
        ((conditional && !from_clause) || clause(n)).then(|| n.id())
    })
}

/// Whether `first` is there whenever `other` is: its innermost branch, if
/// any, holds `other` too.
pub fn always_with(first: Node, other: Node) -> bool {
    branches(first).next().is_none_or(|branch| branches(other).any(|b| b == branch))
}

/// A path of a `%files`, expanded.
struct Entry<'a> {
    path: String,
    pattern: Option<Pattern>,
    /// Whether it is a `%dir`, which holds its directory alone.
    dir: bool,
    /// Whether it is a `%ghost`, which is not in the build root, where the
    /// globs and directories of the other entries are looked for.
    ghost: bool,
    file: Node<'a>,
    range: Range,
}

/// The files listed twice in the `%files` section `node`, and the locales
/// its `%lang` repeat. A section that holds the header of another, in a
/// conditional, has lines of either package: it is skipped.
fn files(doc: &Document, node: Node, values: &HashMap<String, String>) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    let mut entries = Vec::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "files" && n != node {
            return Vec::new();
        }
        if n.kind() != "file" {
            let mut children = n.walk();
            stack.extend(n.named_children(&mut children).collect::<Vec<_>>().into_iter().rev());
            continue;
        }
        let line = doc.node_text(n).lines().next().unwrap_or_default();
        let start = n.start_byte();
        let parsed = parse(line);
        for locale in parsed.repeated_locales {
            let range = doc.range(start..start + line.len());
            found.push(warning(range, LOCALE, &locale));
        }
        if parsed.exclude || parsed.docdir {
            continue;
        }
        for (bytes, path) in parsed.paths {
            let Some(path) = links::expand(path, values, 0) else { continue };
            let path = path.trim_end_matches('/').to_string();
            if !path.starts_with('/') {
                continue;
            }
            let glob = path.contains(['*', '?', '[']) && !path.contains('{');
            let pattern = glob.then(|| Pattern::new(&path).ok()).flatten();
            let range = doc.range(start + bytes.start..start + bytes.end);
            let (dir, ghost) = (parsed.dir, parsed.ghost);
            entries.push(Entry { path, pattern, dir, ghost, file: n, range });
        }
    }
    let mut by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, entry) in entries.iter().enumerate() {
        by_path.entry(&entry.path).or_default().push(i);
    }
    let globs: Vec<(usize, &Pattern)> = entries
        .iter()
        .enumerate()
        .filter_map(|(j, e)| Some((j, e.pattern.as_ref().filter(|_| !e.dir)?)))
        .collect();
    let options = MatchOptions { require_literal_separator: true, ..Default::default() };
    for (i, entry) in entries.iter().enumerate() {
        let path = Path::new(&entry.path);
        let same = by_path[entry.path.as_str()].iter().copied().filter(|&j| j < i);
        // A directory or a glob holds what is below, but not the %ghost files.
        let below = !entry.ghost;
        let containing = path
            .ancestors()
            .skip(1)
            .filter_map(Path::to_str)
            .flat_map(|p| by_path.get(p).into_iter().flatten().copied())
            .filter(|&j| below && !entries[j].dir);
        let matching = globs
            .iter()
            .filter(|_| below && entry.pattern.is_none())
            .filter(|(_, p)| path.ancestors().any(|a| p.matches_path_with(a, options)))
            .map(|&(j, _)| j);
        let first = same
            .chain(containing)
            .chain(matching)
            .find(|&j| always_with(entries[j].file, entry.file));
        if let Some(j) = first {
            let line = entries[j].range.start.line + 1;
            found.push(warning(entry.range, FILE, &format!("{} (line {line})", entry.path)));
        }
    }
    found
}

/// What a line of `%files` holds: its paths, with their bytes in the line,
/// its directives that matter here, and the locales its `%lang` repeat.
#[derive(Default)]
struct Line<'a> {
    paths: Vec<(std::ops::Range<usize>, &'a str)>,
    dir: bool,
    exclude: bool,
    ghost: bool,
    /// `%docdir` names a directory of documentation rather than a file.
    docdir: bool,
    repeated_locales: Vec<String>,
}

/// The directives of rpm's `build/files.cc`, those with arguments first.
const WITH_ARGUMENTS: &[&str] =
    &["attr", "defattr", "verify", "defverify", "dev", "config", "lang", "caps"];
const SIMPLE: &[&str] = &[
    "dir",
    "docdir",
    "doc",
    "ghost",
    "exclude",
    "readme",
    "license",
    "pubkey",
    "missingok",
    "artifact",
    "config",
];

fn parse(line: &str) -> Line<'_> {
    let mut parsed = Line::default();
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        let blank = rest.len() - rest.trim_start().len();
        if blank > 0 {
            i += blank;
            continue;
        }
        let name: String = rest
            .strip_prefix('%')
            .unwrap_or_default()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let after = &rest[1 + name.len().min(rest.len() - 1)..];
        if rest.starts_with('%')
            && WITH_ARGUMENTS.contains(&name.as_str())
            && after.starts_with('(')
        {
            let Some(end) = after.find(')') else { return parsed };
            if name == "lang" {
                let mut seen = Vec::new();
                for locale in after[1..end].split(',').map(str::trim) {
                    if seen.contains(&locale) {
                        parsed.repeated_locales.push(locale.to_string());
                    }
                    seen.push(locale);
                }
            }
            i += 1 + name.len() + end + 1;
        } else if rest.starts_with('%')
            && SIMPLE.contains(&name.as_str())
            && !after.starts_with('{')
        {
            parsed.dir |= name == "dir";
            parsed.exclude |= name == "exclude";
            parsed.ghost |= name == "ghost";
            parsed.docdir |= name == "docdir";
            i += 1 + name.len();
        } else if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            parsed.paths.push((i + 1..i + 1 + end, &quoted[..end]));
            i += end + 2;
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            parsed.paths.push((i..i + end, &rest[..end]));
            i += end;
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    fn found(text: &str) -> Vec<(u32, String)> {
        let macros =
            [("_bindir", "%{_prefix}/bin"), ("_datadir", "/usr/share"), ("_prefix", "/usr")]
                .map(|(name, value)| (name.to_string(), Some(value.to_string())));
        diagnostics(&doc(text), &Rpm { macros: macros.into(), ..Default::default() })
            .into_iter()
            .map(|d| (d.range.start.line, d.message))
            .collect()
    }

    #[test]
    fn dependencies_repeated_by_a_tag_are_duplicates() {
        let text = "\
Name: x
BuildRequires: gcc
BuildRequires:  gcc
Requires: foo >= 1, bar
Requires(post): foo >= 1
BuildArch: noarch
%if 0%{?fedora}
BuildRequires: make
Requires: foo  >= 1
%else
BuildRequires: make
%endif
%package sub
Summary: s
Requires: bar
BuildRequires: gcc
BuildArch: noarch
%description
d
";
        assert_eq!(
            found(text),
            [
                (2, "duplicate-dependency gcc (line 2)".to_string()),
                (8, "duplicate-dependency foo  >= 1 (line 4)".to_string()),
                (15, "duplicate-dependency gcc (line 2)".to_string()),
            ]
        );
    }

    #[test]
    fn files_listed_twice_are_duplicates() {
        let text = "\
Name: x
%files
%dir %{_datadir}/x
%{_datadir}/x/a
%{_datadir}/y
%{_datadir}/y/b
%{_datadir}/y/*.mo
%attr(0755,root,root) %{_bindir}/a %{_bindir}/b
%{_bindir}/*
%{_bindir}/c
%exclude %{_bindir}/d
%ghost %{_bindir}/e
%docdir %{_bindir}
%lang(de,fr,de) /usr/share/locale/x.mo
\"/opt/a b\"
\"/opt/a b\"
%if 0%{?fedora}
%{_datadir}/z
%else
%{_datadir}/z
%endif
%files sub
%{_bindir}/c
%{_bindir}/c
%if %{without flat}
%files libs
%endif
%{_bindir}/c
";
        assert_eq!(
            found(text),
            [
                (5, "file-listed-twice /usr/share/y/b (line 5)".to_string()),
                (6, "file-listed-twice /usr/share/y/*.mo (line 5)".to_string()),
                (7, "file-listed-twice /usr/bin/a (line 9)".to_string()),
                (7, "file-listed-twice /usr/bin/b (line 9)".to_string()),
                (9, "file-listed-twice /usr/bin/c (line 9)".to_string()),
                (13, "duplicate-locale de".to_string()),
                (15, "file-listed-twice /opt/a b (line 15)".to_string()),
            ]
        );
    }
}
