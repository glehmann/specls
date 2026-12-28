//! Macro navigation: definitions, references, highlights and rename. The tags that rpm defines
//! macros from, like `Version:`, are the definitions of these macros.

use std::collections::HashMap;
use std::ops::Range;

use anyhow::{Result, bail};
use lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Location, Position, PrepareRenameResponse, TextEdit,
    WorkspaceEdit,
};
use tree_sitter::Node;

use crate::document::Document;

/// A macro name in the document: the name alone, without `%`, braces or
/// `?`/`!` operators.
#[derive(Debug, PartialEq)]
pub struct Occurrence {
    pub name: String,
    pub bytes: Range<usize>,
    /// Whether this is a `%define`/`%global` of the macro.
    pub definition: bool,
}

/// Every macro name in the document, in document order.
pub fn occurrences(doc: &Document) -> Vec<Occurrence> {
    nodes(doc).filter_map(|node| occurrence(doc, node)).collect()
}

fn occurrence(doc: &Document, node: Node) -> Option<Occurrence> {
    let parent = node.parent()?;
    let field = |name| parent.child_by_field_name(name) == Some(node);
    let (definition, bytes) = match (node.kind(), parent.kind()) {
        ("identifier", "macro_definition") if field("name") => (true, node.byte_range()),
        ("identifier", "macro_undefinition") if field("name") => (false, node.byte_range()),
        // Its name starts with the `%`, as in `%bcond_with tests`.
        ("identifier", "macro_parametric_expansion") if field("name") => {
            let start = node.start_byte();
            (false, start + usize::from(doc.text[start..].starts_with('%'))..node.end_byte())
        }
        ("identifier", "conditional_expansion") if field("condition") => (false, node.byte_range()),
        // %{name} and %{name args}: the name is the first child after `%{`.
        ("identifier", "macro_expansion") if parent.named_child(0) == Some(node) => {
            (false, node.byte_range())
        }
        ("simple_macro", _) => (false, node.byte_range()),
        ("negated_macro", _) => (false, node.start_byte() + 1..node.end_byte()),
        _ => return None,
    };
    let name = doc.text.get(bytes.clone())?.to_string();
    Some(Occurrence { name, bytes, definition })
}

/// The occurrence under the cursor, if any; the cursor may sit right after
/// the name.
fn at(doc: &Document, position: Position) -> Option<Occurrence> {
    let offset = doc.offset(position);
    occurrences(doc).into_iter().find(|o| o.bytes.start <= offset && offset <= o.bytes.end)
}

/// The definitions of `name` in the document, with their continuation lines.
pub fn definition_texts(doc: &Document, name: &str) -> Vec<String> {
    occurrences(doc)
        .iter()
        .filter(|o| o.definition && o.name == name)
        .map(|o| crate::sysmacros::block(&doc.text, doc.position(o.bytes.start).line as usize))
        .collect()
}

/// The name of the macro under the cursor, if any.
pub fn name_at(doc: &Document, position: Position) -> Option<String> {
    at(doc, position).map(|o| o.name)
}

fn location(doc: &Document, bytes: &Range<usize>) -> Location {
    Location::new(doc.uri.clone(), doc.range(bytes.clone()))
}

/// The definitions of the macro at `position`, or the `%bcond` lines of the build option there.
pub fn definitions(doc: &Document, position: Position) -> Vec<Location> {
    let target = at(doc, position);
    let found: Vec<Location> = occurrences(doc)
        .iter()
        .filter(|o| o.definition && Some(&o.name) == target.as_ref().map(|t| &t.name))
        .map(|o| location(doc, &o.bytes))
        .collect();
    match option_at(doc, position, target) {
        Some(option) if found.is_empty() => bconds(doc, &option),
        _ => found,
    }
}

/// The build option of `%bcond` at `position`: the `x` of `%{with x}` and `%{without x}`, or of
/// the macro `%{with_x}` that `%bcond` defines.
fn option_at(doc: &Document, position: Position, target: Option<Occurrence>) -> Option<String> {
    if let Some(option) = target.as_ref().and_then(|t| t.name.strip_prefix("with_")) {
        return Some(option.to_string());
    }
    let offset = doc.offset(position);
    let root = doc.tree.root_node();
    [offset, offset.saturating_sub(1)].into_iter().find_map(|offset| {
        let node = root.descendant_for_byte_range(offset, offset)?;
        let parent = node.parent()?;
        let with = |n: Node| matches!(doc.node_text(n), "with" | "without");
        let option = match parent.kind() {
            "with_operator" => node.kind() == "identifier",
            "macro_expansion" => {
                parent.child_by_field_name("argument") == Some(node)
                    && parent.named_child(0).is_some_and(with)
            }
            _ => false,
        };
        option.then(|| doc.node_text(node).trim().to_string())
    })
}

/// The options of the `%bcond`, `%bcond_with` and `%bcond_without` lines declaring `option`.
fn bconds(doc: &Document, option: &str) -> Vec<Location> {
    let mut found = Vec::new();
    let mut cursor = doc.tree.walk();
    'walk: loop {
        let node = cursor.node();
        let name = node.child_by_field_name("name").map(|n| doc.node_text(n));
        if node.kind() == "macro_parametric_expansion"
            && name.is_some_and(|n| n.trim_start_matches('%').starts_with("bcond"))
            && let Some(argument) = node.child_by_field_name("argument")
            && doc.node_text(argument).trim() == option
        {
            found.push(location(doc, &argument.byte_range()));
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    found
}

/// A macro rpm defines from a tag of the preamble, or the tag itself.
#[derive(PartialEq)]
enum TagMacro {
    /// Like `%{version}` from `Version:`; the uppercase ones, like
    /// `%{VERSION}`, come from the main package only.
    Named { tag: String, main: bool },
    /// Like `%{SOURCE1}` or `%{S:1}` from `Source1:`.
    Numbered { patch: bool, number: u32 },
}

impl TagMacro {
    /// Whether rpm defines this macro from `tag`.
    fn comes_from(&self, tag: &TagMacro) -> bool {
        match (self, tag) {
            (Self::Named { tag: a, main }, Self::Named { tag: b, main: in_main }) => {
                a == b && (*in_main || !main)
            }
            _ => self == tag,
        }
    }
}

fn tag_macro(name: &str) -> Option<TagMacro> {
    for (prefix, patch) in [("SOURCE", false), ("PATCH", true)] {
        if let Some(number) = name.strip_prefix(prefix).and_then(|n| n.parse().ok()) {
            return Some(TagMacro::Numbered { patch, number });
        }
    }
    let tag = name.to_lowercase();
    (crate::links::TAG_MACROS.contains(&tag.as_str())
        && (name == tag || name == tag.to_uppercase()))
    .then(|| TagMacro::Named { main: name != tag, tag })
}

/// The nodes of the document, in document order.
pub fn nodes(doc: &Document) -> impl Iterator<Item = Node<'_>> {
    let mut cursor = doc.tree.walk();
    let mut next = Some(cursor.node());
    std::iter::from_fn(move || {
        let node = next?;
        let mut moved = cursor.goto_first_child() || cursor.goto_next_sibling();
        while !moved && cursor.goto_parent() {
            moved = cursor.goto_next_sibling();
        }
        next = moved.then(|| cursor.node());
        Some(node)
    })
}

/// The uses of the tags, with their place: the macros rpm defines from them, the patches that
/// `%patch` applies, and the sources that `%setup` unpacks with `-a` and `-b`.
fn tag_uses(doc: &Document) -> Vec<(TagMacro, Range<usize>)> {
    let mut found = Vec::new();
    for node in nodes(doc) {
        match node.kind() {
            "macro_source" | "macro_patch" => found.extend(numbered_use(doc, node)),
            "patch_macro" => {
                let numbers = crate::checks::applied_by(doc.node_text(node)).into_iter();
                found.extend(numbers.map(|(number, bytes)| {
                    let start = node.start_byte();
                    (
                        TagMacro::Numbered { patch: true, number },
                        start + bytes.start..start + bytes.end,
                    )
                }));
            }
            "macro_option" if node.parent().is_some_and(|n| n.kind().ends_with("setup_macro")) => {
                let text = doc.node_text(node);
                let number = text.strip_prefix("-a").or_else(|| text.strip_prefix("-b"));
                if let Some(number) = number.and_then(|n| n.trim().parse().ok()) {
                    found.push((TagMacro::Numbered { patch: false, number }, node.byte_range()));
                }
            }
            _ => {
                let used = occurrence(doc, node).filter(|o| !o.definition);
                found.extend(used.and_then(|o| Some((tag_macro(&o.name)?, o.bytes))));
            }
        }
    }
    found
}

/// The `SOURCE1` of `%{SOURCE1}`, or the `S:1` of `%{S:1}`, which are no macro names.
fn numbered_use(doc: &Document, node: Node) -> Option<(TagMacro, Range<usize>)> {
    let text = doc.node_text(node);
    if !text.ends_with(':') {
        return Some((tag_macro(text)?, node.byte_range()));
    }
    let mut expansion = node.parent()?;
    while expansion.kind() != "macro_expansion" {
        expansion = expansion.parent()?;
    }
    let argument = expansion.child_by_field_name("argument")?;
    let number = doc.node_text(argument).trim().parse().ok()?;
    let patch = node.kind() == "macro_patch";
    Some((TagMacro::Numbered { patch, number }, node.start_byte()..argument.end_byte()))
}

/// The tags rpm defines macros from, with the place of their name, like `Version:`.
fn macro_tags(doc: &Document) -> Vec<(TagMacro, Range<usize>)> {
    let numbered = crate::checks::tags(doc).into_iter().filter_map(|t| {
        let tag = TagMacro::Numbered { patch: t.patch, number: t.number? };
        Some((tag, t.node.named_child(0)?.byte_range()))
    });
    let named = nodes(doc).filter_map(|node| {
        let main = node.kind() == "preamble_tag";
        let name = node.named_child(0).filter(|_| main || node.kind() == "package_tag")?;
        let tag = doc.node_text(name).trim_end_matches(':').to_lowercase();
        crate::links::TAG_MACROS
            .contains(&tag.as_str())
            .then(|| (TagMacro::Named { tag, main }, name.byte_range()))
    });
    numbered.chain(named).collect()
}

/// The line of the tag whose name is at `name`.
fn tag_line(doc: &Document, name: &Range<usize>) -> lsp_types::Range {
    let mut range = doc.range(name.clone());
    let line = doc.line(range.end.line as usize);
    range.end.character = line.encode_utf16().count() as u32;
    range
}

/// The one of `uses` at `offset`, which may be right after it.
fn tag_use_at(uses: &[(TagMacro, Range<usize>)], offset: usize) -> Option<&TagMacro> {
    let mut found = uses.iter().filter(|(_, b)| b.start <= offset && offset <= b.end);
    // The last one is the one that starts there, when two of them touch.
    found.next_back().map(|(used, _)| used)
}

/// The lines of the tags rpm defines the macro at `position` from, like
/// `Version:` for `%{version}`, and `Source1:` for `%{SOURCE1}`.
pub fn tags(doc: &Document, position: Position) -> Vec<lsp_types::Range> {
    let uses = tag_uses(doc);
    let Some(target) = tag_use_at(&uses, doc.offset(position)) else { return Vec::new() };
    macro_tags(doc)
        .iter()
        .filter(|(tag, _)| target.comes_from(tag))
        .map(|(_, name)| tag_line(doc, name))
        .collect()
}

/// The definitions of the macro at `position`, and its uses. Without a `%define`, they are the tags
/// rpm defines it from, and the uses of these tags. The position may also be on the line of a tag.
fn places(doc: &Document, position: Position) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let offset = doc.offset(position);
    let all = occurrences(doc);
    let target = all
        .iter()
        .find(|o| o.bytes.start <= offset && offset <= o.bytes.end)
        .map(|o| o.name.clone());
    let (definitions, uses): (Vec<Occurrence>, Vec<Occurrence>) =
        all.into_iter().filter(|o| target.as_ref() == Some(&o.name)).partition(|o| o.definition);
    let tag_uses = tag_uses(doc);
    let used = tag_use_at(&tag_uses, offset);
    if definitions.is_empty() && (target.is_none() || used.is_some()) {
        let (tags, names): (Vec<TagMacro>, Vec<Range<usize>>) = macro_tags(doc)
            .into_iter()
            .filter(|(tag, name)| match &used {
                Some(used) => used.comes_from(tag),
                None => doc.position(name.start).line == position.line,
            })
            .unzip();
        if !tags.is_empty() {
            let uses = tag_uses.iter();
            let uses = uses.filter(|(used, _)| tags.iter().any(|tag| used.comes_from(tag)));
            return (names, uses.map(|(_, bytes)| bytes.clone()).collect());
        }
    }
    let bytes = |found: Vec<Occurrence>| found.into_iter().map(|o| o.bytes).collect();
    (bytes(definitions), bytes(uses))
}

/// The uses of the macro or of the tag at `position`, and its definitions with
/// `include_declaration`, in document order.
pub fn references(doc: &Document, position: Position, include_declaration: bool) -> Vec<Location> {
    let (mut definitions, uses) = places(doc, position);
    definitions.retain(|_| include_declaration);
    let mut found = [definitions, uses].concat();
    found.sort_by_key(|bytes| bytes.start);
    found.iter().map(|bytes| location(doc, bytes)).collect()
}

/// The places of the macro or of the tag whose name is at `position`.
pub fn highlights(doc: &Document, position: Position) -> Vec<DocumentHighlight> {
    let (definitions, uses) = places(doc, position);
    let offset = doc.offset(position);
    if !definitions.iter().chain(&uses).any(|b| b.start <= offset && offset <= b.end) {
        return Vec::new();
    }
    let highlight = |bytes: &Range<usize>, kind| DocumentHighlight {
        range: doc.range(bytes.clone()),
        kind: Some(kind),
    };
    let writes = definitions.iter().map(|b| highlight(b, DocumentHighlightKind::WRITE));
    writes.chain(uses.iter().map(|b| highlight(b, DocumentHighlightKind::READ))).collect()
}

/// Only macros defined in the document can be renamed: renaming a use of a
/// system macro like `%{_bindir}` would break the spec.
pub fn prepare_rename(doc: &Document, position: Position) -> Option<PrepareRenameResponse> {
    let target = at(doc, position)?;
    occurrences(doc)
        .iter()
        .any(|o| o.definition && o.name == target.name)
        .then(|| PrepareRenameResponse::Range(doc.range(target.bytes)))
}

pub fn rename(doc: &Document, position: Position, new_name: &str) -> Result<Option<WorkspaceEdit>> {
    let new_name = new_name.trim_start_matches('%');
    let mut chars = new_name.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        bail!("invalid macro name: {new_name}");
    }
    if prepare_rename(doc, position).is_none() {
        return Ok(None);
    }
    let Some(target) = at(doc, position) else { return Ok(None) };
    let edits = occurrences(doc)
        .iter()
        .filter(|o| o.name == target.name)
        .map(|o| TextEdit::new(doc.range(o.bytes.clone()), new_name.to_string()))
        .collect();
    Ok(Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), edits)]))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    const SPEC: &str = "\
%global srcname foo
%{!?with_x: %global with_x 0}
Name: %{srcname}
URL: https://example.org/%srcname
%if %{with_x}
Requires: %{srcname}-x
%endif

%description
%{srcname} demo.

%build
%make_build NAME=%!srcname
%{?srcname:echo yes}
%undefine srcname
";

    fn names(doc: &Document) -> Vec<(String, String, bool)> {
        occurrences(doc)
            .into_iter()
            .map(|o| (o.name, doc.text[o.bytes].to_string(), o.definition))
            .collect()
    }

    #[test]
    fn occurrences_cover_every_macro_form() {
        let d = doc(SPEC);
        let found = names(&d);
        let srcname: Vec<_> = found.iter().filter(|(n, ..)| n == "srcname").collect();
        assert_eq!(srcname.len(), 8, "{found:?}");
        assert!(srcname.iter().all(|(n, text, _)| n == text));
        assert_eq!(srcname.iter().filter(|(.., def)| *def).count(), 1);
        assert!(found.contains(&("with_x".into(), "with_x".into(), true)));
        assert!(found.contains(&("make_build".into(), "make_build".into(), false)));
        // A call with arguments, without the `%` its name node starts with.
        let d = doc("%bcond_with tests\n");
        assert_eq!(names(&d), [("bcond_with".into(), "bcond_with".into(), false)]);
    }

    #[test]
    fn navigation_finds_definitions_and_references() {
        let d = doc(SPEC);
        // On `srcname` in `Name: %{srcname}`.
        let at = Position::new(2, 10);
        let defs = definitions(&d, at);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].range.start, Position::new(0, 8));
        assert_eq!(references(&d, at, true).len(), 8);
        assert_eq!(references(&d, at, false).len(), 7);
        let writes = highlights(&d, at)
            .iter()
            .filter(|h| h.kind == Some(DocumentHighlightKind::WRITE))
            .count();
        assert_eq!(writes, 1);
        // Nothing under the cursor in plain text.
        assert!(definitions(&d, Position::new(9, 13)).is_empty());
    }

    #[test]
    fn build_options_lead_to_their_bcond() {
        let d = doc("\
%bcond_without smb
%bcond lto 1
%global with_own 1
%if %{with smb} && %{without lto}
%endif
%build
%configure %{?with_lto:--lto} %{with smb} %{with_own}
");
        let lines = |line, character| -> Vec<(u32, u32)> {
            definitions(&d, Position::new(line, character))
                .iter()
                .map(|l| (l.range.start.line, l.range.start.character))
                .collect()
        };
        assert_eq!(lines(3, 12), [(0, 15)]);
        assert_eq!(lines(3, 31), [(1, 7)]);
        assert_eq!(lines(6, 15), [(1, 7)]);
        assert_eq!(lines(6, 38), [(0, 15)]);
        // A with_ macro the spec defines leads to its definition only.
        assert_eq!(lines(6, 47), [(2, 8)]);
        assert_eq!(lines(6, 3), []);
    }

    #[test]
    fn tag_macros_lead_to_their_tags() {
        let d = doc("\
Name: foo
Version: 1.0
Source: a.tgz
Source3: b.tgz
Patch1: fix.patch
%package libs
Summary: libs
Version: 2.0
%prep
echo %{version} %{VERSION} %{SOURCE3} %SOURCE0 %{S:3} %{P:1} %{PATCH1} %{other}
");
        let lines = |character| -> Vec<u32> {
            tags(&d, Position::new(9, character)).iter().map(|r| r.start.line).collect()
        };
        // %{version} from both packages, %{VERSION} from the main one.
        assert_eq!(lines(8), [1, 7]);
        assert_eq!(lines(20), [1]);
        assert_eq!(
            tags(&d, Position::new(9, 8))[0],
            lsp_types::Range::new(Position::new(1, 0), Position::new(1, 12))
        );
        // Right after the name, and an unnumbered Source as Source0.
        assert_eq!(lines(36), [3]);
        assert_eq!(lines(39), [2]);
        assert_eq!(lines(49), [3]);
        assert_eq!(lines(56), [4]);
        assert_eq!(lines(64), [4]);
        assert!(lines(73).is_empty());
        // After a Vendor with an <email>.
        let d = doc("Vendor: Example <a@example.com>\nVersion: 1\n%prep\necho %{version}\n");
        assert!(!d.tree.root_node().has_error());
        assert_eq!(tags(&d, Position::new(3, 9))[0].start.line, 1);
    }

    #[test]
    fn tags_have_the_uses_of_their_macros_as_references() {
        let d = doc("\
Name: foo
Version: 1.0
Release: 3%{?dist}
Source0: %{name}-%{version}.tgz
Source01: b.tgz
Patch0001: fix.patch
Patch2: other.patch
%package libs
Version: 2.0
%prep
%setup -q -a 1
%autosetup -N -b1
%patch1 -p1
%patch -P 1 -P2 -p1
%{S:1} %{SOURCE1} %SOURCE1 %{?SOURCE1} %{P:1} %{PATCH1}
%if \"%{release}\" == \"3\"
%endif
echo %{VERSION} %{lua: print(rpm.expand(\"%{version}\"))} %RELEASE
");
        let found = |line, character, declaration| -> Vec<(u32, String)> {
            references(&d, Position::new(line, character), declaration)
                .iter()
                .map(|l| {
                    (
                        l.range.start.line,
                        d.text[d.offset(l.range.start)..d.offset(l.range.end)].to_string(),
                    )
                })
                .collect()
        };
        let owned = |found: &[(u32, &str)]| -> Vec<(u32, String)> {
            found.iter().map(|(line, text)| (*line, text.to_string())).collect()
        };
        let release = [(2, "Release:"), (15, "release"), (17, "RELEASE")];
        assert_eq!(found(2, 3, true), owned(&release));
        assert_eq!(found(2, 3, false), owned(&release[1..]));
        // From its value and from its uses too, but not from a macro in the value.
        assert_eq!(found(2, 9, true), owned(&release));
        assert_eq!(found(15, 9, true), owned(&release));
        assert_eq!(found(2, 14, true), owned(&[(2, "dist")]));
        // %{VERSION} is the one of the main package.
        assert_eq!(found(1, 0, false), owned(&[(3, "version"), (17, "VERSION"), (17, "version")]));
        assert_eq!(found(8, 0, false), owned(&[(3, "version"), (17, "version")]));
        let source = [(4, "Source01:"), (10, "-a 1"), (11, "-b1"), (14, "S:1"), (14, "SOURCE1")];
        let source = [&source[..], &[(14, "SOURCE1"), (14, "SOURCE1")]].concat();
        assert_eq!(found(4, 0, true), owned(&source));
        let patch = [(12, "patch1"), (13, "1"), (14, "P:1"), (14, "PATCH1")];
        assert_eq!(found(5, 0, false), owned(&patch));
        // %patch leads to the tag.
        for (line, character) in [(12, 4), (13, 10)] {
            assert_eq!(tags(&d, Position::new(line, character))[0].start.line, 5);
        }
        // Only the name of a tag highlights its uses.
        assert_eq!(highlights(&d, Position::new(2, 3)).len(), 3);
        assert!(highlights(&d, Position::new(2, 9)).is_empty());
        // A %define hides the tag.
        let d = doc("%global version 1\nVersion: %{version}\n");
        assert_eq!(references(&d, Position::new(1, 12), true).len(), 2);
    }

    #[test]
    fn rename_only_touches_local_macros() {
        let d = doc(SPEC);
        let edit = rename(&d, Position::new(2, 10), "%pkgname").unwrap().unwrap();
        let edits = &edit.changes.unwrap()[&d.uri];
        assert_eq!(edits.len(), 8);
        assert!(edits.iter().all(|e| e.new_text == "pkgname"));
        // %make_build is not defined in the spec.
        assert!(prepare_rename(&d, Position::new(12, 3)).is_none());
        assert!(rename(&d, Position::new(2, 10), "bad name").is_err());
    }
}
