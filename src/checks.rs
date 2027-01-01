//! specls's own checks, on what the linters do not see: the syntax errors,
//! as the spec is typed, the patch files in the spec's directory, whether
//! the patches are applied, the macros nothing defines, those nothing uses,
//! the dependencies no package provides, or not in the version required, the
//! duplicates, and the lines rpm no longer needs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString, Position, Range};
use tree_sitter::Node;

use crate::document::Document;
use crate::evr;
use crate::{conditions, leftovers, links, macros};

/// The diagnostics of specls's checks, the macros checked against those of
/// `rpm`, when known, which also evaluate the conditions.
pub fn diagnostics(doc: &Document, rpm: Option<&crate::sysmacros::Rpm>) -> Vec<Diagnostic> {
    let mut found = syntax(doc);
    found.extend(patches(doc));
    found.extend(duplicate_numbers(doc));
    found.extend(empty_descriptions(doc));
    found.extend(leftovers::diagnostics(doc));
    found.extend(crate::duplicates::diagnostics(doc, rpm.unwrap_or(&Default::default())));
    if let Some(rpm) = rpm {
        let known = &rpm.macros;
        let undefined = undefined_macros(doc, known);
        // A package that is not installed defines the undefined macros, and
        // its other macros may use those of the spec.
        if undefined.is_empty() {
            found.extend(unused_macros(doc, rpm));
        }
        found.extend(undefined);
        let inactive = conditions::inactive(doc, known);
        // rpm doesn't read the branches the build skips.
        found.retain(|d| {
            !matches!(&d.code, Some(NumberOrString::String(code))
                if [DUPLICATE_NUMBER, EMPTY_DESCRIPTION, leftovers::BUILDROOT, leftovers::CLEANING, leftovers::DEFATTR].contains(&code.as_str()))
                || !inactive
                    .iter()
                    .any(|i| i.range.start <= d.range.start && d.range.end <= i.range.end)
        });
        found.extend(inactive);
    }
    found
}

pub const SYNTAX: &str = "syntax-error";

/// The syntax errors of the parser, on the first line of the innermost
/// errors, like an `%if` without `%endif`: warnings, as the parser may be
/// wrong where rpm is not.
pub fn syntax(doc: &Document) -> Vec<Diagnostic> {
    let mut found = parse_errors(doc);
    // The parser accepts this text, which rpm ignored before 4.20.
    found.extend(macros::nodes(doc).filter(|n| n.kind() == "extra_text").map(|n| {
        let at = n.start_byte();
        let directive = doc.text[..at].split_whitespace().next_back().unwrap_or_default();
        warning(doc.range(n.byte_range()), SYNTAX, &format!("extra text after `{directive}`"))
    }));
    for (at, option) in missing_arguments(doc) {
        // The parser rejects some of these lines too.
        if !found.iter().any(|d| d.range.start.line == at.start.line) {
            found.push(warning(at, SYNTAX, &format!("missing argument of `{option}`")));
        }
    }
    found
}

/// The options without their argument at the end of the `%setup`, `%patch`,
/// `%autosetup` and `%autopatch` lines, like `%patch -P`, which rpm rejects.
fn missing_arguments(doc: &Document) -> Vec<(Range, &str)> {
    let mut found = Vec::new();
    for node in macros::nodes(doc) {
        // The letters of the options that take an argument.
        let letters = match node.kind() {
            "setup_macro" => "abn",
            "patch_macro" => "bdFopPz",
            "autosetup_macro" => "abnpS",
            "autopatch_macro" => "mMp",
            _ => continue,
        };
        let text = doc.node_text(node);
        let mut words = text.split_whitespace().skip(1);
        while let Some(word) = words.next() {
            let Some(options) = word.strip_prefix('-') else { continue };
            if options.find(|c| letters.contains(c)).is_some_and(|i| i + 1 == options.len())
                && words.next().is_none()
            {
                let start = node.start_byte() + word.as_ptr() as usize - text.as_ptr() as usize;
                found.push((doc.range(start..start + word.len()), word));
            }
        }
    }
    found
}

fn parse_errors(doc: &Document) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    if !doc.tree.root_node().has_error() {
        return found;
    }
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        let node = cursor.node();
        if visit && node.kind() == "missing_tag" {
            // `%if 0` makes a comment of its lines.
            if !crate::conditions::never_read(doc, node) {
                let line = node.start_position().row;
                let start = doc.offset(Position::new(line as u32, 0));
                let text = doc.line(line);
                let blanks = text.len() - text.trim_start().len();
                let at = doc.range(start + blanks..start + text.trim_end().len());
                found.push(warning(at, SYNTAX, "line without a tag"));
            }
        } else if visit && node.is_missing() {
            let at = doc.range(node.start_byte()..node.start_byte());
            found.push(warning(at, SYNTAX, &format!("missing {}", node.kind())));
        } else if visit && node.is_error() && !has_error_inside(node) {
            let line = node.start_position().row;
            let text = &doc.text[node.start_byte()..];
            let first = text.lines().next().unwrap_or_default().trim_end();
            let at = doc.range(node.start_byte()..node.start_byte() + first.len());
            let shown: String = first.trim().chars().take(60).collect();
            let details = if shown.is_empty() {
                format!("at line {}", line + 1)
            } else {
                format!("near `{shown}`")
            };
            found.push(warning(at, SYNTAX, &details));
        }
        // Into the nodes with errors only, but the missing tags reported above.
        if visit && node.has_error() && node.kind() != "missing_tag" && cursor.goto_first_child() {
            continue;
        }
        if cursor.goto_next_sibling() {
            visit = true;
        } else if cursor.goto_parent() {
            visit = false;
        } else {
            return found;
        }
    }
}

pub fn is_syntax(diagnostic: &Diagnostic) -> bool {
    matches!(&diagnostic.code, Some(NumberOrString::String(code)) if code == SYNTAX)
}

/// Drop the syntax errors, and the syntax of ALT Linux, on the lines of an
/// error of rpm, which tells more.
pub fn prefer_rpm_errors(diagnostics: &mut Vec<Diagnostic>) {
    let rpm = |d: &&Diagnostic| matches!(&d.code, Some(NumberOrString::String(code)) if code == "specfile-error");
    let lines: Vec<u32> = diagnostics.iter().filter(rpm).map(|d| d.range.start.line).collect();
    let syntax = |d: &Diagnostic| {
        is_syntax(d) || d.code == Some(NumberOrString::String(crate::alt::ALT_ONLY.into()))
    };
    diagnostics.retain(|d| !syntax(d) || !lines.contains(&d.range.start.line));
}

fn has_error_inside(node: Node) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.has_error())
}

/// A `Source` or `Patch` tag: its number, its value expanded, if its macros
/// are simple, and its line.
pub struct Tag<'a> {
    pub node: Node<'a>,
    pub patch: bool,
    pub number: Option<u32>,
    pub value: Option<String>,
    pub range: Range,
}

pub fn tags(doc: &Document) -> Vec<Tag<'_>> {
    let values = links::macro_values(doc);
    let mut tags = Vec::new();
    // Patch: and Source: without a number take the next one.
    let mut next: HashMap<bool, u32> = HashMap::new();
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        let node = cursor.node();
        if visit && node.kind() == "preamble_tag" {
            tags.extend(tag(doc, node, &values, &mut next));
        }
        if visit && cursor.goto_first_child() {
            continue;
        }
        if cursor.goto_next_sibling() {
            visit = true;
        } else if cursor.goto_parent() {
            visit = false;
        } else {
            return tags;
        }
    }
}

fn tag<'a>(
    doc: &Document,
    node: Node<'a>,
    values: &HashMap<String, String>,
    next: &mut HashMap<bool, u32>,
) -> Option<Tag<'a>> {
    let name = doc.node_text(node.named_child(0)?).trim_end_matches(':').to_lowercase();
    let (patch, digits) = match (name.strip_prefix("patch"), name.strip_prefix("source")) {
        (Some(digits), _) => (true, digits),
        (_, Some(digits)) => (false, digits),
        _ => return None,
    };
    let number = match digits {
        "" => *next.get(&patch).unwrap_or(&0),
        digits => digits.parse().ok()?,
    };
    next.insert(patch, number + 1);
    let value = node.child_by_field_name("value")?;
    let value = links::expand(doc.node_text(value).trim(), values, 0);
    let line = node.start_position().row;
    let range = doc.range(node.start_byte()..node.start_byte() + doc.line(line).len());
    Some(Tag { node, patch, number: Some(number), value, range })
}

/// The name rpmlint gives it, as it only reports it on the built packages.
pub const EMPTY_DESCRIPTION: &str = "no-description-tag";

/// The `%description` sections without text: rpm drops their comments, and
/// the text of a conditional is on lines of its own.
fn empty_descriptions(doc: &Document) -> Vec<Diagnostic> {
    let sections = crate::warnings::sections(&doc.text);
    let no_text = |line: &str| {
        let line = line.trim();
        let directive = line.split_whitespace().next().unwrap_or_default();
        line.is_empty()
            || line.starts_with('#')
            || ["%dnl", "%else", "%endif"].contains(&directive)
            || directive.starts_with("%if")
            || directive.starts_with("%elif")
    };
    let mut found = Vec::new();
    let mut stack = vec![doc.tree.root_node()];
    while let Some(node) = stack.pop() {
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
        let row = node.start_position().row;
        if node.kind() == "description"
            && sections[row] == ("description", row)
            && (row + 1..doc.line_count())
                .take_while(|&r| sections[r].1 == row)
                .all(|r| no_text(doc.line(r)))
        {
            let header = doc.line(row).trim_end();
            let start = node.start_byte();
            let range = doc.range(start..start + header.len());
            found.push(warning(range, EMPTY_DESCRIPTION, &format!("{header} is empty")));
        }
    }
    found.sort_by_key(|d| d.range.start);
    found
}

pub const DUPLICATE_NUMBER: &str = "duplicate-number";

/// The sources and the patches whose number another one always has, which rpm
/// rejects without telling their line.
fn duplicate_numbers(doc: &Document) -> Vec<Diagnostic> {
    let tags = tags(doc);
    let always_with = |first: &Tag, other: &Tag| {
        first.patch == other.patch && crate::duplicates::always_with(first.node, other.node)
    };
    // The number of a tag without one depends on the tags before it, which
    // may be in a conditional.
    let sure = |i: usize| {
        let name = tags[i].node.named_child(0).map_or("", |n| doc.node_text(n));
        name.contains(|c: char| c.is_ascii_digit())
            || tags[..i].iter().all(|t| t.patch != tags[i].patch || always_with(t, &tags[i]))
    };
    let duplicate = |(i, tag): (usize, &Tag)| {
        let number = tag.number?;
        let (_, first) = tags[..i].iter().enumerate().find(|(j, first)| {
            first.number == tag.number && always_with(first, tag) && sure(*j) && sure(i)
        })?;
        let kind = if tag.patch { "Patch" } else { "Source" };
        let details = format!("{kind}{number} (line {})", first.range.start.line + 1);
        Some(Diagnostic {
            severity: Some(DiagnosticSeverity::ERROR),
            ..warning(tag.range, DUPLICATE_NUMBER, &details)
        })
    };
    tags.iter().enumerate().filter_map(duplicate).collect()
}

fn patches(doc: &Document) -> Vec<Diagnostic> {
    let Some(dir) = links::doc_dir(doc) else { return Vec::new() };
    let tags = tags(doc);
    let mut found = Vec::new();
    let stored = stored_sources(&dir).filter(|_| !built_by_another(doc, &dir));
    for tag in &tags {
        let Some(value) = tag.value.as_deref().filter(|v| !v.contains("://")) else { continue };
        if links::local_path(&dir, value).is_some() {
            continue;
        }
        if tag.patch {
            found.push(warning(tag.range, "patch-not-found", value));
        } else if let Some(stored) = &stored
            && !links::basename(value).is_some_and(|name| stored.contains(name))
        {
            found.push(warning(tag.range, "source-not-found", value));
        }
    }
    // On the last patch, else at the top.
    let at = tags.iter().rev().find(|t| t.patch).map_or(Range::default(), |t| t.range);
    found.extend(
        undeclared(doc, &dir, &tags).iter().map(|name| warning(at, "patch-not-declared", name)),
    );
    found.extend(unapplied(doc, &tags));
    found
}

/// Whether another spec beside `doc` names it: it may be a source that this
/// spec builds, with files that only exist during the build.
fn built_by_another(doc: &Document, dir: &Path) -> bool {
    let Some(path) = links::doc_path(doc) else { return false };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "spec") && *p != path)
            .any(|p| std::fs::read_to_string(p).is_ok_and(|text| text.contains(name)))
    })
}

/// The sources kept out of the repository of the spec, from the list of their
/// checksums: `sources`, as in Fedora, or `SOURCES/sha1.lst`, as in Mageia.
/// `None` without a list, as nothing tells then where the sources are.
fn stored_sources(dir: &Path) -> Option<HashSet<String>> {
    let text = ["sources", "../SOURCES/sha1.lst"]
        .iter()
        .find_map(|list| std::fs::read_to_string(dir.join(list)).ok())?;
    let name = |line: &str| {
        // `SHA512 (foo.tgz) = 1234…`, or `1234…  foo.tgz`.
        let (name, checksum) = line
            .split_once(" (")
            .and_then(|(_, rest)| rest.rsplit_once(") = "))
            .or_else(|| line.split_once(char::is_whitespace).map(|(sum, name)| (name, sum)))?;
        let hexadecimal = checksum.len() >= 32 && checksum.bytes().all(|b| b.is_ascii_hexdigit());
        hexadecimal.then(|| name.trim_start().to_string())
    };
    let names: HashSet<String> = text.lines().filter_map(|l| name(l.trim())).collect();
    // Another file may have this name.
    (!names.is_empty() || text.trim().is_empty()).then_some(names)
}

/// The patch files of the spec's directory named neither by the spec, when it
/// is alone there and all its sources and patches are known, nor by the
/// other files there, like the patch lists a spec includes.
fn undeclared(doc: &Document, dir: &Path, tags: &[Tag]) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let names: Vec<String> =
        entries.filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned())).collect();
    let specs = names.iter().filter(|n| n.ends_with(".spec")).count();
    if specs > 1 || tags.iter().any(|t| t.value.is_none()) {
        return Vec::new();
    }
    let declared: BTreeSet<&str> =
        tags.iter().filter_map(|t| links::basename(t.value.as_deref()?)).collect();
    let is_patch = |n: &str| n.ends_with(".patch") || n.ends_with(".diff");
    // The small text files, but the spec, which the editor may be changing.
    let others: Vec<String> = names
        .iter()
        .filter(|n| !is_patch(n) && !n.ends_with(".spec"))
        .map(|n| dir.join(n))
        .filter(|p| p.metadata().is_ok_and(|m| m.is_file() && m.len() < 1 << 20))
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect();
    let mut found: Vec<String> = names
        .into_iter()
        .filter(|n| is_patch(n))
        .filter(|n| !declared.contains(n.as_str()) && !doc.text.contains(n.as_str()))
        .filter(|n| !others.iter().any(|text| text.contains(n.as_str())))
        .collect();
    found.sort();
    found
}

/// The patch files to declare, and the line of the last `Patch` tag, else of
/// the last `Source` tag, after which to declare them.
pub fn undeclared_patches(doc: &Document) -> (Vec<String>, Option<u32>) {
    let Some(dir) = links::doc_dir(doc) else { return (Vec::new(), None) };
    let tags = tags(doc);
    let last =
        |patch: bool| tags.iter().rev().find(|t| t.patch == patch).map(|t| t.range.start.line);
    (undeclared(doc, &dir, &tags), last(true).or_else(|| last(false)))
}

/// The numbered patches no `%patch` applies, unless `%autosetup` or
/// `%autopatch` applies them all.
fn unapplied(doc: &Document, tags: &[Tag]) -> Vec<Diagnostic> {
    let text = &doc.text;
    let auto = text.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("%autopatch")
            || l.starts_with("%{autopatch")
            || (l.starts_with("%autosetup") && !l.split_whitespace().any(|w| w == "-N"))
    });
    if auto || text.contains("%{patches}") || text.contains("%patches") {
        return Vec::new();
    }
    let mut applied = BTreeSet::new();
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        let node = cursor.node();
        if visit && node.kind() == "patch_macro" {
            applied.extend(applied_by(doc.node_text(node)).into_iter().map(|(n, _)| n));
        }
        if visit && cursor.goto_first_child() {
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
    // Applied by hand, like `git am %{PATCH1}`.
    for prefix in ["%{PATCH", "%PATCH", "%{P:"] {
        for (i, _) in text.match_indices(prefix) {
            let digits: String =
                text[i + prefix.len()..].chars().take_while(char::is_ascii_digit).collect();
            applied.extend(digits.parse::<u32>().ok());
        }
    }
    tags.iter()
        .filter(|t| t.patch)
        .filter_map(|t| Some((t, t.number?)))
        .filter(|(_, n)| !applied.contains(n))
        .map(|(t, n)| warning(t.range, "patch-not-applied", &format!("Patch{n}")))
        .collect()
}

/// The patches a `%patch` line applies, with the place in the line that names them: `%patchN`,
/// `-P N`, `-PN`, and its positional numbers, or Patch0 alone, as rpm before 4.18.
pub fn applied_by(line: &str) -> Vec<(u32, std::ops::Range<usize>)> {
    let named = |text: &str| {
        let start = text.as_ptr() as usize - line.as_ptr() as usize;
        start..start + text.len()
    };
    let mut words = line.split_whitespace();
    let Some(patch) = words.next().and_then(|w| w.strip_prefix('%')) else { return Vec::new() };
    let Some(number) = patch.strip_prefix("patch") else { return Vec::new() };
    let mut numbers: Vec<_> = number.parse().ok().map(|n| (n, named(patch))).into_iter().collect();
    let mut legacy_zero = numbers.is_empty();
    while let Some(word) = words.next() {
        let number = match word {
            "-P" => words.next(),
            // Options taking a value.
            "-p" | "-b" | "-z" | "-d" | "-F" | "-o" => {
                words.next();
                None
            }
            w if w.starts_with("-P") => Some(&w[2..]),
            w if !w.starts_with('-') => Some(w),
            _ => None,
        };
        if let Some((n, text)) = number.and_then(|text| Some((text.parse().ok()?, text))) {
            numbers.push((n, named(text)));
            legacy_zero = false;
        }
    }
    if legacy_zero {
        numbers.push((0, named(patch)));
    }
    numbers
}

/// The macros rpmbuild defines as it parses the spec, which `rpm --showrc`
/// does not list, from rpm's `build/` sources.
const RPMBUILD_MACROS: &[&str] = &[
    "_builddir",
    "_buildrootdir",
    "_docdir",
    "_enable_debug_packages",
    "_licensedir",
    "_top_builddir",
    "__file_lineno",
    "__file_name",
    "builddir",
    "buildroot",
    "buildsubdir",
    "patch",
    "setup",
    "specpartsdir",
];

/// Whether the spec defines macros in ways specls does not follow: other
/// files, and `%{expand:}` or Lua code. The changelog can mention them, and
/// so can the comments, where rpm expands the macros, but not `%%define`.
pub fn defines_dynamically(doc: &Document) -> bool {
    let mut code = String::new();
    let mut from = 0;
    let mut stack = vec![doc.tree.root_node()];
    while let Some(node) = stack.pop() {
        if ["comment", "changelog"].contains(&node.kind()) {
            code.push_str(&doc.text[from..node.start_byte()]);
            if node.kind() == "comment" {
                code.push_str(&doc.node_text(node).replace("%%", ""));
            }
            from = node.end_byte();
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    code.push_str(&doc.text[from..]);
    // `macros.` is Lua only in Lua code: elsewhere, it is a file, like
    // `%{_rpmmacrodir}/macros.foo`.
    let lua = code.split("%{lua").skip(1).any(|rest| {
        let lua = &rest[..conditions::closing(rest).unwrap_or(rest.len())];
        ["rpm.define", "macros."].iter().any(|t| lua.contains(t))
    });
    lua || ["%include", "%load", "%{load:", "%%define", "%%global"].iter().any(|t| code.contains(t))
}

/// The macros the spec uses that neither it, nor rpm, `known`, nor its tags
/// define, like a typo in a name, or a macro of a package not installed.
/// The uses specls cannot be sure of are skipped: those under a condition,
/// like `%{?name}` or in an `%if`, in the arguments of builtins, like
/// `%{expand:}` and `%{lua:}`, in the changelog, and the short names without
/// braces, which may be formats rpm leaves alone, like `date +%Y%m%d`.
fn undefined_macros(doc: &Document, known: &HashMap<String, Option<String>>) -> Vec<Diagnostic> {
    if defines_dynamically(doc) {
        return Vec::new();
    }
    let occurrences = macros::occurrences(doc);
    let mut defined: HashSet<String> =
        occurrences.iter().filter(|o| o.definition).map(|o| o.name.clone()).collect();
    for tag in tag_names(doc).into_iter().filter(|t| links::TAG_MACROS.contains(&t.as_str())) {
        defined.insert(tag.to_uppercase());
        defined.insert(tag);
    }
    occurrences
        .iter()
        .filter(|o| !o.definition && !defined.contains(&o.name) && !known.contains_key(&o.name))
        .filter(|o| !defined_by_rpmbuild(&o.name) && !build_option(&o.name) && checked(doc, o))
        .map(|o| warning(doc.range(o.bytes.clone()), UNDEFINED_MACRO, &format!("%{{{}}}", o.name)))
        .collect()
}

pub const UNDEFINED_MACRO: &str = "undefined-macro";
pub const UNUSED_MACRO: &str = "unused-macro";

/// The definitions of the macros that nothing uses: neither the spec, where
/// the name appears nowhere else, nor `rpm`, whose macros the spec may set,
/// like `%global debug_package %{nil}`, or which may read them. The names
/// that start with `_` are rpm's settings, which its code reads too.
fn unused_macros(doc: &Document, rpm: &crate::sysmacros::Rpm) -> Vec<Diagnostic> {
    if defines_dynamically(doc) {
        return Vec::new();
    }
    let occurrences = macros::occurrences(doc);
    let definitions =
        |name: &str| occurrences.iter().filter(|o| o.definition && o.name == name).count();
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let mentions = |name: &str| {
        doc.text
            .match_indices(name)
            .filter(|&(i, _)| {
                !word(doc.text[..i].chars().next_back())
                    && !word(doc.text[i + name.len()..].chars().next())
            })
            .count()
    };
    let root = doc.tree.root_node();
    occurrences
        .iter()
        .filter(|o| o.definition && !o.name.starts_with('_') && !rpm.words.contains(&o.name))
        .filter(|o| mentions(&o.name) == definitions(&o.name))
        .filter_map(|o| {
            let node = root.descendant_for_byte_range(o.bytes.start, o.bytes.end)?.parent()?;
            let text = doc.node_text(node).trim_end();
            let range = doc.range(node.start_byte()..node.start_byte() + text.len());
            (node.kind() == "macro_definition").then(|| Diagnostic {
                severity: Some(DiagnosticSeverity::HINT),
                tags: Some(vec![DiagnosticTag::UNNECESSARY]),
                ..warning(range, UNUSED_MACRO, &format!("%{{{}}}", o.name))
            })
        })
        .collect()
}

/// The undefined macros of `diagnostics` that a package of the repositories
/// defines, which the spec likely gets from a build dependency: hints, rather
/// than warnings, that name the package.
pub fn macros_of_packages(
    doc: &Document,
    diagnostics: &mut [Diagnostic],
    available: &crate::repos::Available,
) {
    let code = Some(NumberOrString::String(UNDEFINED_MACRO.into()));
    for diagnostic in diagnostics.iter_mut().filter(|d| d.code == code) {
        let name = &doc.text[doc.offset(diagnostic.range.start)..doc.offset(diagnostic.range.end)];
        if let Some(package) = available.defining(name) {
            diagnostic.severity = Some(DiagnosticSeverity::HINT);
            diagnostic.message = format!(
                "{UNDEFINED_MACRO} %{{{name}}}: defined by {}, which is not installed",
                package.name
            );
        }
    }
}

/// The tags of the spec, in lowercase, like `version`: from its lines, like
/// rpm, rather than from its syntax tree, where an error may hide them.
fn tag_names(doc: &Document) -> Vec<String> {
    doc.text
        .lines()
        .filter_map(|line| {
            let (tag, _) = line.split_once(':')?;
            let tag = tag.split_once('(').map_or(tag, |(tag, _)| tag).trim_end();
            let alphanumeric = tag.chars().all(|c| c.is_ascii_alphanumeric());
            (alphanumeric && tag.starts_with(|c: char| c.is_ascii_alphabetic()))
                .then(|| tag.to_lowercase())
        })
        .collect()
}

/// The macros rpmbuild defines, like `%{buildroot}` or `%{SOURCE1}`.
pub fn defined_by_rpmbuild(name: &str) -> bool {
    let numbered = ["SOURCEURL", "PATCHURL", "SOURCE", "PATCH"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    numbered || RPMBUILD_MACROS.contains(&name)
}

/// The `%{with_x}` of `%bcond`, and those of `--with`, which only some builds
/// define.
fn build_option(name: &str) -> bool {
    ["with_", "without_", "_with_", "_without_"].iter().any(|p| name.starts_with(p))
}

/// Whether the use of a macro is one specls is sure rpm expands.
fn checked(doc: &Document, occurrence: &macros::Occurrence) -> bool {
    let root = doc.tree.root_node();
    let Some(node) = root.descendant_for_byte_range(occurrence.bytes.start, occurrence.bytes.end)
    else {
        return false;
    };
    let braced =
        node.kind() == "identifier" && node.parent().is_some_and(|p| p.kind() == "macro_expansion");
    if !braced && occurrence.name.len() < 4 {
        return false;
    }
    let mut ancestor = Some(node);
    while let Some(node) = ancestor {
        if node.is_error() {
            return false;
        }
        let builtin = || {
            let mut cursor = node.walk();
            node.named_children(&mut cursor).any(|c| c.kind() == "builtin")
        };
        match node.kind() {
            "macro_undefinition"
            | "negated_macro"
            | "conditional_expansion"
            | "if_statement"
            | "ifarch_statement"
            | "ifos_statement"
            | "changelog" => return false,
            "macro_expansion" if builtin() => return false,
            _ => {}
        }
        ancestor = node.parent();
    }
    true
}

pub const PACKAGE_NOT_FOUND: &str = "package-not-found";
pub const VERSION_NOT_AVAILABLE: &str = "version-not-available";

/// The dependencies of `doc` that neither the packages `built` by the
/// workspace, with their versions, nor those of the repositories,
/// `available`, provide, or not in the version required. The names the
/// repositories don't list, like files, are left alone. They are errors, as
/// the build or the installation fails, but for the weak dependencies.
pub fn missing_packages(
    doc: &Document,
    built: &HashMap<String, Vec<String>>,
    available: &crate::repos::Available,
) -> Vec<Diagnostic> {
    let packages = crate::packages::Packages::of(doc);
    let main = packages.built.first().map(|b| format!("{}-", b.package.name));
    let check = |r: crate::packages::Required| {
        let theirs = available.versions(&r.name)?;
        let ours = built.get(&r.name).map_or(&[][..], Vec::as_slice);
        let (code, details) = if ours.is_empty() && theirs.is_empty() {
            (PACKAGE_NOT_FOUND, r.name)
        } else if ours.iter().chain(theirs).any(|v| evr::satisfies(&r.version, v))
            // A macro of the spec may build this subpackage, like %ghc_lib_subpackage.
            || ours.is_empty() && main.as_ref().is_some_and(|main| r.name.starts_with(main))
        {
            return None;
        } else {
            let found = [("the workspace builds", ours), ("the repositories have", theirs)]
                .into_iter()
                .filter(|(_, versions)| !versions.is_empty())
                .map(|(who, versions)| format!("{who} {}", latest(versions)))
                .collect::<Vec<_>>()
                .join(", ");
            let required = r.version.trim_end_matches("-%");
            (VERSION_NOT_AVAILABLE, format!("{} {required}: {found}", r.name))
        };
        Some(Diagnostic { severity: Some(severity(r.weak)), ..warning(r.range, code, &details) })
    };
    packages.required.into_iter().filter_map(check).collect()
}

/// The three latest of `versions`, from the latest.
fn latest(versions: &[String]) -> String {
    let mut versions: Vec<&str> =
        versions.iter().map(|v| v.trim_start_matches("= ").trim_end_matches("-%")).collect();
    versions.sort_by(|a, b| evr::compare(b, a));
    // An open spec is also one of those of the workspace.
    versions.dedup();
    if versions.len() > 3 {
        versions.truncate(3);
        versions.push("…");
    }
    versions.join(", ")
}

fn severity(weak: bool) -> DiagnosticSeverity {
    if weak { DiagnosticSeverity::WARNING } else { DiagnosticSeverity::ERROR }
}

pub fn warning(range: Range, check: &str, details: &str) -> Diagnostic {
    Diagnostic {
        range,
        severity: Some(DiagnosticSeverity::WARNING),
        code: Some(NumberOrString::String(check.to_string())),
        source: Some("specls".to_string()),
        message: format!("{check} {details}"),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::parser;

    #[test]
    fn the_latest_versions_are_shown_once() {
        let shown =
            |versions: &[&str]| latest(&versions.iter().map(|v| v.to_string()).collect::<Vec<_>>());
        assert_eq!(shown(&["= 2-%", "= 10-1", "= 2-%", "= 2"]), "10-1, 2");
        assert_eq!(shown(&["= 1", "= 2", "= 3", "= 4", "= 4"]), "4, 3, 2, …");
    }

    #[test]
    fn syntax_errors_are_on_the_first_line_of_the_innermost_errors() {
        let found = |text: &str| -> Vec<(u32, String)> {
            let d = crate::document::tests::doc(text);
            syntax(&d).into_iter().map(|d| (d.range.start.line, d.message)).collect()
        };
        assert_eq!(
            found("Name: x\n%if 0%{?a}\nRequires: y\n%description\nd\n"),
            [(1, "syntax-error near `%if 0%{?a}`".to_string())]
        );
        assert_eq!(found("Name: x\nVersion: %{x\n%description\nd\n")[0].0, 1);
        assert!(found("Name: x\n%if 1\nRequires: y\n%endif\n").is_empty());
    }

    #[test]
    fn lines_without_a_tag_and_tags_without_a_value_differ() {
        let d = crate::document::tests::doc(
            "Name: x\nVersion:\n%if 0%{?a}\n  rm -f *.orig \n%endif\n%build\nx\n",
        );
        let found: Vec<(Range, String)> =
            syntax(&d).into_iter().map(|d| (d.range, d.message)).collect();
        let at = |line, from, to| Range::new(Position::new(line, from), Position::new(line, to));
        assert_eq!(
            found,
            [
                (at(1, 8, 8), "syntax-error missing value".to_string()),
                (at(3, 2, 14), "syntax-error line without a tag".to_string()),
            ]
        );
    }

    #[test]
    fn the_lines_no_build_reads_need_no_tag() {
        let lines = |text: &str| -> Vec<u32> {
            let d = crate::document::tests::doc(&format!("Name: x\n{text}%build\nx\n"));
            syntax(&d).iter().map(|d| d.range.start.line).collect()
        };
        assert!(lines("%if 0\nrm a\n%endif\n").is_empty());
        assert!(lines("%if 0\n%if %a\nrm a\n%else\nrm b\n%endif\n%endif\n").is_empty());
        assert_eq!(lines("%if 0\nrm a\n%else\nrm b\n%endif\n"), [4]);
        assert_eq!(lines("%if 1\nrm a\n%elif %a\nrm b\n%else\nrm c\n%endif\n"), [2]);
        assert_eq!(lines("%if %a\nrm a\n%elif 0\nrm b\n%else\nrm c\n%endif\n"), [2, 6]);
        // A build on another system, or with another macro, reads these.
        assert_eq!(lines("%ifarch 0\nrm a\n%endif\n"), [2]);
        assert_eq!(lines("%if_with 0\nrm a\n%endif\n"), [2]);
        assert_eq!(lines("%if \"%{a}\" == \"1\"\nrm a\n%endif\n"), [2]);
    }

    #[test]
    fn the_text_after_else_and_endif_is_a_syntax_error() {
        let found = |text: &str| -> Vec<(Range, String)> {
            let d = crate::document::tests::doc(text);
            syntax(&d).into_iter().map(|d| (d.range, d.message)).collect()
        };
        let at = |line, from, to| Range::new(Position::new(line, from), Position::new(line, to));
        assert_eq!(
            found("Name: x\n%if 1\n%else foo\n%endif # a\n%build\n%if 1\nx\n  %endif 1 2\n"),
            [
                (at(2, 6, 9), "syntax-error extra text after `%else`".to_string()),
                (at(7, 9, 12), "syntax-error extra text after `%endif`".to_string()),
            ]
        );
    }

    #[test]
    fn the_options_without_their_argument_are_syntax_errors() {
        let found = |line: &str| -> Vec<String> {
            let d = crate::document::tests::doc(&format!("Name: x\n%prep\n{line}\n\n%build\nx\n"));
            syntax(&d).into_iter().map(|d| d.message).collect()
        };
        for (line, option) in [
            ("%patch -P", "-P"),
            ("%patch -P 0 -b", "-b"),
            ("%setup -q -a", "-a"),
            ("%autosetup -p", "-p"),
        ] {
            assert_eq!(found(line), [format!("syntax-error missing argument of `{option}`")]);
        }
        // Once, for those the parser rejects.
        for line in ["%setup -n", "%autopatch -m", "%autopatch -p"] {
            assert_eq!(found(line).len(), 1, "{line}");
        }
        for line in [
            "%patch -P 0 -p1 -b .orig",
            "%patch -P0 -R",
            "%setup -q -T -c",
            "%setup -qn foo -a 1",
            "%setup -q %{?x:-a 1}",
            "%autosetup -N -n %{name}-b",
            "%autopatch -p1 -v",
        ] {
            assert!(found(line).is_empty(), "{line}");
        }
    }

    #[test]
    fn the_macros_of_packages_are_hints() {
        let d = crate::document::tests::doc("Name: foo\n%build\n%{py3_build} %{py3_typo}\n");
        let mut found = undefined_macros(&d, &HashMap::new());
        let available = crate::repos::Available::parse(
            "python3-rpm-macros\t3.13\tmacros\trpm_macro(py3_build)\n",
        );
        macros_of_packages(&d, &mut found, &available);
        let found: Vec<_> =
            found.iter().map(|d| (d.severity.unwrap(), d.message.as_str())).collect();
        assert_eq!(
            found,
            [
                (
                    DiagnosticSeverity::HINT,
                    "undefined-macro %{py3_build}: defined by python3-rpm-macros, which is not installed"
                ),
                (DiagnosticSeverity::WARNING, "undefined-macro %{py3_typo}"),
            ]
        );
    }

    #[test]
    fn undefined_macros_are_those_nothing_defines() {
        let text = "\
%global srcname foo
Name: %{srcname}
Version: 1
Release: 1%{?dist}
Source0: a.tgz
%description
%{name} %{VERSION} %{epoch} %{typo_macro} %{expand:%{bar}} %{lua: print(\"%{baz}\")}
%{?with_x:%{qux}} %{defined zap} %{S:1}
%prep
%setup -q -n %{buildsubdir}
date +%Y%m%d %SOURCE0 %{_bindir} %make_buidl %{with_tests}
%if 0%{?fedora}
%{fedonly}
%endif
%define foo() %{-n*} %1 %{1} %*
%undefine nothere
%changelog
* Mon Jan 01 2024 A <a@b> - 1-1
- %{inchangelog}
";
        let known: HashMap<String, Option<String>> =
            ["_bindir", "defined", "expand", "lua"].map(|name| (name.into(), None)).into();
        let found = |text: &str| -> Vec<(u32, String)> {
            let d = crate::document::tests::doc(text);
            undefined_macros(&d, &known)
                .into_iter()
                .map(|d| (d.range.start.line, d.message))
                .collect()
        };
        assert_eq!(
            found(text),
            [
                (6, "undefined-macro %{epoch}".to_string()),
                (6, "undefined-macro %{typo_macro}".to_string()),
                (10, "undefined-macro %{make_buidl}".to_string()),
            ]
        );
        // Nothing when the spec defines macros in ways specls does not follow.
        assert!(found(&format!("%{{lua: rpm.define('epoch 1')}}\n{text}")).is_empty());
    }

    #[test]
    fn unused_macros_are_those_nothing_uses() {
        let text = "\
%global srcname foo
%global unused 1
%define twice 1
%define twice 2
%global unused_too() \\
  echo %1
%global debug_package %{nil}
%global forgeurl https://example.com
%global _lto_cflags %{nil}
%global in_lua 1
%global used_by_def 1
%global def %{used_by_def}
Name: %{srcname}
%description
%{def} %{lua: print(rpm.expand('%in_lua'))} %{unused_toolong}
";
        let rpm = crate::sysmacros::Rpm {
            words: ["debug_package", "forgeurl"].map(String::from).into(),
            ..Default::default()
        };
        let found = |text: &str| -> Vec<(u32, u32, String)> {
            let d = crate::document::tests::doc(text);
            unused_macros(&d, &rpm)
                .into_iter()
                .map(|d| (d.range.start.line, d.range.end.line, d.message))
                .collect()
        };
        assert_eq!(
            found(text),
            [
                (1, 1, "unused-macro %{unused}".to_string()),
                (2, 2, "unused-macro %{twice}".to_string()),
                (3, 3, "unused-macro %{twice}".to_string()),
                (4, 5, "unused-macro %{unused_too}".to_string()),
            ]
        );
        // Nothing when the spec defines macros in ways specls does not follow.
        assert!(found(&format!("{text}%include other.inc\n")).is_empty());
    }

    #[test]
    fn patch_lines_apply_their_numbers() {
        let numbers = |line| applied_by(line).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(numbers("%patch0 -p1"), [0]);
        assert_eq!(numbers("%patch12 -p1 -b .x"), [12]);
        assert_eq!(numbers("%patch -P 3 -p 1"), [3]);
        assert_eq!(numbers("%patch -P3 -P4"), [3, 4]);
        assert_eq!(numbers("%patch 5 6 -p1"), [5, 6]);
        assert_eq!(numbers("%patch -p1"), [0]);
    }

    #[test]
    fn sources_are_found_or_stored() {
        let dir = std::env::temp_dir().join(format!("specls-sources-{}", std::process::id()));
        let (specs, sources) = (dir.join("SPECS"), dir.join("SOURCES"));
        std::fs::create_dir_all(&specs).unwrap();
        std::fs::create_dir_all(&sources).unwrap();
        std::fs::write(specs.join("a.conf"), "").unwrap();
        std::fs::write(sources.join("b.conf"), "").unwrap();
        let text = "\
Name: foo
Version: 1
Source0: %{name}-%{version}.tgz
Source1: a.conf
Source2: b.conf
Source3: https://example.org/c.tgz
Source4: %{unknown}.tgz
Source5: with space.der
Source6: missing.tgz
";
        let uri = links::file_uri(&specs.join("foo.spec")).unwrap();
        let d = Document::new(&mut parser(), uri, 1, text.into()).unwrap();
        let found = || -> Vec<(u32, String)> {
            diagnostics(&d, None).into_iter().map(|d| (d.range.start.line, d.message)).collect()
        };
        // Nothing tells whether they are stored elsewhere.
        assert_eq!(found(), []);
        std::fs::write(specs.join("sources"), "not a list of checksums\n").unwrap();
        assert_eq!(found(), []);
        let sum = "0123456789abcdef".repeat(4);
        let missing = [(8, "source-not-found missing.tgz".to_string())];
        let lines = format!("{sum}  foo-1.tgz\n{sum}  with space.der\n");
        std::fs::write(specs.join("sources"), &lines).unwrap();
        assert_eq!(found(), missing);
        let tagged = format!("SHA512 (foo-1.tgz) = {sum}\nSHA512 (with space.der) = {sum}\n");
        std::fs::write(specs.join("sources"), tagged).unwrap();
        assert_eq!(found(), missing);
        std::fs::remove_file(specs.join("sources")).unwrap();
        std::fs::write(sources.join("sha1.lst"), lines).unwrap();
        assert_eq!(found(), missing);
        std::fs::write(specs.join("bar.spec"), "Name: bar\n").unwrap();
        assert_eq!(found(), missing);
        // It may build foo.spec, with files of its own.
        std::fs::write(specs.join("bar.spec"), "Name: bar\nSource1: foo.spec\n").unwrap();
        assert_eq!(found(), []);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn descriptions_have_a_text() {
        let text = "\
Name: foo
%description

# TODO
%package a
Summary: a
%description a
%if %{x}
The a.
%endif
%package b
Summary: b
%description b
%{summary}.
%package c
Summary: c
%description c

%if %{x}
%package -n d
Summary: d
%description -n d
%endif
%if 0
%description e
%endif
%files
";
        let rpm = crate::sysmacros::Rpm::default();
        let found: Vec<(u32, String)> = diagnostics(&crate::document::tests::doc(text), Some(&rpm))
            .into_iter()
            .filter(|d| d.code == Some(NumberOrString::String(EMPTY_DESCRIPTION.into())))
            .map(|d| (d.range.start.line, d.message))
            .collect();
        assert_eq!(
            found,
            [
                (1, "no-description-tag %description is empty".to_string()),
                (16, "no-description-tag %description c is empty".to_string()),
                (21, "no-description-tag %description -n d is empty".to_string()),
            ]
        );
    }

    #[test]
    fn macros_defined_dynamically() {
        let dynamic = |text: &str| defines_dynamically(&crate::document::tests::doc(text));
        assert!(dynamic("Name: foo\n%{load:macros.foo}\n"));
        assert!(dynamic("Name: foo\n%{expand:%%global a 1}\n"));
        assert!(dynamic("Name: foo\n%{lua: if true then rpm.define(\"a 1\") end}\n"));
        assert!(dynamic("Name: foo\n%{lua:\nlocal t = {}\nmacros.a = 1}\n"));
        // rpm expands the macros of the comments.
        assert!(dynamic("Name: foo\n# %{load:macros.foo}\n"));
        assert!(!dynamic(
            "\
Name: foo
#%%global a 1
Source1: macros.foo
%define b %{lua: print(1)}
%build
# Not %%define
cp %{SOURCE1} macros.foo
%changelog
* Mon Jan 01 2024 A <a@b.c> - 1-1
- Use %%global instead of %%define, and rpm.define.
"
        ));
    }

    #[test]
    fn numbers_are_used_once() {
        let found = |text: &str| -> Vec<(u32, String)> {
            let rpm = crate::sysmacros::Rpm::default();
            diagnostics(&crate::document::tests::doc(text), Some(&rpm))
                .into_iter()
                .filter(|d| d.code == Some(NumberOrString::String(DUPLICATE_NUMBER.into())))
                .inspect(|d| assert_eq!(d.severity, Some(DiagnosticSeverity::ERROR)))
                .map(|d| (d.range.start.line, d.message))
                .collect()
        };
        assert_eq!(
            found(
                "\
Patch42: a
Patch042: b
Source42: c
Source: d
Source43: e
"
            ),
            [
                (1, "duplicate-number Patch42 (line 1)".to_string()),
                (4, "duplicate-number Source43 (line 4)".to_string()),
            ]
        );
        // Only one of them is read, or the number of Patch: is not known.
        assert_eq!(
            found(
                "\
Patch1: a
%if 0
Patch1: b
%endif
%if %{x}
Patch2: c
%else
Patch2: d
%endif
Patch: e
Patch3: f
"
            ),
            []
        );
    }

    #[test]
    fn patches_are_found_declared_and_applied() {
        let dir = std::env::temp_dir().join(format!("specls-checks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["a.patch", "b.patch", "stray.patch", "used-by-name.diff", "listed.patch"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        std::fs::write(dir.join("foo.patches"), "Patch10: listed.patch\n").unwrap();
        let text = "\
Name: foo
Source0: foo.tgz
Patch0: a.patch
Patch1: b.patch
Patch2: missing.patch
Patch3: https://example.org/remote.patch
%prep
%setup -q
%patch -P0 -p1
cat used-by-name.diff | patch -p1
git am %{PATCH2}
";
        let uri = links::file_uri(&dir.join("foo.spec")).unwrap();
        std::fs::write(dir.join("foo.spec"), text).unwrap();
        let d = Document::new(&mut parser(), uri.clone(), 1, text.into()).unwrap();
        let found: Vec<(u32, String)> =
            diagnostics(&d, None).into_iter().map(|d| (d.range.start.line, d.message)).collect();
        assert_eq!(
            found,
            [
                (4, "patch-not-found missing.patch".to_string()),
                (5, "patch-not-declared stray.patch".to_string()),
                (3, "patch-not-applied Patch1".to_string()),
                (5, "patch-not-applied Patch3".to_string()),
            ]
        );
        // Declared at once, after the last patch, and completed after a Patch tag.
        let actions = crate::actions::actions(&d, Range::default(), &[], None, true, &[]);
        let lsp_types::CodeActionOrCommand::CodeAction(declare) = &actions[0] else { panic!() };
        assert_eq!(declare.title, "Declare stray.patch");
        let edit = &declare.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri][0];
        assert_eq!((edit.range.start.line, edit.new_text.as_str()), (6, "Patch4: stray.patch\n"));
        let typed =
            Document::new(&mut parser(), uri.clone(), 2, format!("{text}Patch4: st")).unwrap();
        let items =
            crate::completion::complete(&typed, lsp_types::Position::new(11, 10), None, Vec::new);
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["listed.patch", "stray.patch"]);
        // All applied by %autosetup, and unknown sources tell nothing of the files.
        let text = "Name: foo\nSource0: %{url}/foo.tgz\nPatch0: a.patch\n%prep\n%autosetup -p1\n";
        let d = Document::new(&mut parser(), uri, 1, text.into()).unwrap();
        assert!(diagnostics(&d, None).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
