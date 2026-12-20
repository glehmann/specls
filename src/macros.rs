//! Macro navigation: definitions, references, highlights and rename.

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
    let mut found = Vec::new();
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        if visit {
            found.extend(occurrence(doc, cursor.node()));
        }
        if visit && cursor.goto_first_child() {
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

/// A macro rpm defines from a tag of the preamble.
enum TagMacro {
    /// Like `%{version}` from `Version:`; the uppercase ones, like
    /// `%{VERSION}`, come from the main package only.
    Named { tag: String, main: bool },
    /// Like `%{SOURCE1}` or `%{S:1}` from `Source1:`.
    Numbered { patch: bool, number: u32 },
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

/// The tag macro at `offset`: a macro name, or the `SOURCE1` of
/// `%{SOURCE1}` and the `S:` of `%{S:1}`, which are no macro names.
fn tag_macro_at(doc: &Document, offset: usize) -> Option<TagMacro> {
    if let Some(o) = occurrences(doc).into_iter().find(|o| o.bytes.contains(&offset)) {
        return tag_macro(&o.name);
    }
    let mut node = doc.tree.root_node().descendant_for_byte_range(offset, offset)?;
    while !matches!(node.kind(), "macro_source" | "macro_patch") {
        node = node.parent()?;
    }
    let text = doc.node_text(node);
    if !text.ends_with(':') {
        return tag_macro(text);
    }
    let mut expansion = node.parent()?;
    while expansion.kind() != "macro_expansion" {
        expansion = expansion.parent()?;
    }
    let number = doc.node_text(expansion.child_by_field_name("argument")?).trim().parse().ok()?;
    Some(TagMacro::Numbered { patch: node.kind() == "macro_patch", number })
}

/// The lines of the tags rpm defines the macro at `position` from, like
/// `Version:` for `%{version}`, and `Source1:` for `%{SOURCE1}`.
pub fn tags(doc: &Document, position: Position) -> Vec<lsp_types::Range> {
    let offset = doc.offset(position);
    // The cursor may sit right after the name.
    let Some(target) =
        tag_macro_at(doc, offset).or_else(|| tag_macro_at(doc, offset.checked_sub(1)?))
    else {
        return Vec::new();
    };
    match target {
        TagMacro::Numbered { patch, number } => crate::checks::tags(doc)
            .into_iter()
            .filter(|t| t.patch == patch && t.number == Some(number))
            .map(|t| t.range)
            .collect(),
        TagMacro::Named { tag, main } => {
            let mut found = Vec::new();
            let mut cursor = doc.tree.walk();
            let mut visit = true;
            loop {
                let node = cursor.node();
                let kinds: &[&str] =
                    if main { &["preamble_tag"] } else { &["preamble_tag", "package_tag"] };
                if visit
                    && kinds.contains(&node.kind())
                    && let Some(name) = node.named_child(0)
                    && doc.node_text(name).trim_end_matches(':').eq_ignore_ascii_case(&tag)
                {
                    let start = node.start_position();
                    let end = node.start_byte() - start.column + doc.line(start.row).len();
                    found.push(doc.range(node.start_byte()..end));
                }
                if visit && cursor.goto_first_child() {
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
    }
}

pub fn references(doc: &Document, position: Position, include_declaration: bool) -> Vec<Location> {
    let Some(target) = at(doc, position) else { return Vec::new() };
    occurrences(doc)
        .iter()
        .filter(|o| o.name == target.name && (include_declaration || !o.definition))
        .map(|o| location(doc, &o.bytes))
        .collect()
}

pub fn highlights(doc: &Document, position: Position) -> Vec<DocumentHighlight> {
    let Some(target) = at(doc, position) else { return Vec::new() };
    occurrences(doc)
        .iter()
        .filter(|o| o.name == target.name)
        .map(|o| DocumentHighlight {
            range: doc.range(o.bytes.clone()),
            kind: Some(if o.definition {
                DocumentHighlightKind::WRITE
            } else {
                DocumentHighlightKind::READ
            }),
        })
        .collect()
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
