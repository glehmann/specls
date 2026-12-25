//! Quick fixes for the names that nothing provides or defines: a package, or
//! a macro, with a similar name.

use std::collections::{BTreeSet, HashMap};

use lsp_types::{
    CodeAction, CodeActionKind, Diagnostic, NumberOrString, Range, TextEdit, WorkspaceEdit,
};

use crate::checks::{PACKAGE_NOT_FOUND, UNDEFINED_MACRO};
use crate::document::Document;

/// How many names are offered.
const OFFERED: usize = 3;

#[derive(Debug, PartialEq)]
pub enum Wrong {
    Package(String),
    Macro(String),
}

/// The name that `diagnostic` is about, when `doc` still has it there: the
/// findings come after the changes of the buffer. A package name written with
/// macros is left alone.
pub fn wrong(doc: &Document, diagnostic: &Diagnostic) -> Option<Wrong> {
    let Some(NumberOrString::String(code)) = &diagnostic.code else { return None };
    let Range { start, end } = diagnostic.range;
    let name = doc.text.get(doc.offset(start)..doc.offset(end))?.to_string();
    let details = diagnostic.message.strip_prefix(code.as_str())?.trim();
    match code.as_str() {
        PACKAGE_NOT_FOUND if details == name => Some(Wrong::Package(name)),
        // Not when a package defines it: then it is no typo.
        UNDEFINED_MACRO if details == format!("%{{{name}}}") => Some(Wrong::Macro(name)),
        _ => None,
    }
}

/// The fixes of `diagnostic`, whose range is `name`, with the most similar of `names`.
pub fn fixes<'a>(
    doc: &Document,
    diagnostic: &Diagnostic,
    name: &str,
    names: impl Iterator<Item = &'a str>,
) -> Vec<CodeAction> {
    let similar = similar(name, names);
    let only = similar.len() == 1;
    similar
        .into_iter()
        .map(|new| CodeAction {
            title: format!("Change {name} to {new}"),
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: Some(vec![diagnostic.clone()]),
            edit: Some(WorkspaceEdit::new(HashMap::from([(
                doc.uri.clone(),
                vec![TextEdit::new(diagnostic.range, new.to_string())],
            )]))),
            is_preferred: Some(only),
            ..Default::default()
        })
        .collect()
}

/// The names the most similar to `name`, the closest first: one typo for each
/// four letters, and three at most.
fn similar<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let most = (name.chars().count() / 4).clamp(1, 3);
    let found: BTreeSet<(usize, &str)> = names
        .filter(|new| *new != name)
        .filter_map(|new| Some((distance(name, new, most)?, new)))
        .collect();
    found.into_iter().take(OFFERED).map(|(_, new)| new).collect()
}

/// How many letters to add, remove, change or swap with the next one to write
/// `b` rather than `a`, unless it is more than `most`.
fn distance(a: &str, b: &str, most: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > most * 4 {
        return None;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > most {
        return None;
    }
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let changed = last[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut least = changed.min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                least = least.min(before[j - 2] + 1);
            }
            row.push(least);
        }
        if row.iter().all(|&n| n > most) {
            return None;
        }
        before = std::mem::replace(&mut last, row);
    }
    Some(last[b.len()]).filter(|&n| n <= most)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    #[test]
    fn similar_names_are_the_closest_first() {
        let names = ["openssl-devel", "openssl", "openslp-devel", "openssl3-devel", "gcc", "make"];
        let similar = |name| similar(name, names.into_iter());
        assert_eq!(similar("opensl-devel"), ["openslp-devel", "openssl-devel", "openssl3-devel"]);
        assert_eq!(similar("gc"), ["gcc"]);
        assert_eq!(similar("mkae"), ["make"]);
        assert_eq!(similar("cmake"), ["make"]);
        assert!(similar("make").is_empty());
        assert!(similar("rust").is_empty());
    }

    #[test]
    fn the_wrong_name_is_replaced() {
        let d = doc("Name: x\nBuildRequires: gcc, opensl-devel >= 3\nRequires: %{name}-lib\n");
        let missing = |line, from, to, name: &str| {
            let at = |c| lsp_types::Position::new(line, c);
            crate::checks::warning(Range::new(at(from), at(to)), PACKAGE_NOT_FOUND, name)
        };
        let found = missing(1, 20, 32, "opensl-devel");
        assert_eq!(wrong(&d, &found), Some(Wrong::Package("opensl-devel".into())));
        let fixes = fixes(&d, &found, "opensl-devel", ["openssl-devel"].into_iter());
        assert_eq!(fixes[0].title, "Change opensl-devel to openssl-devel");
        let edit = &fixes[0].edit.clone().unwrap().changes.unwrap()[&d.uri][0];
        assert_eq!((edit.range, edit.new_text.as_str()), (found.range, "openssl-devel"));
        // The text changed since, or has a macro.
        assert_eq!(wrong(&d, &missing(1, 15, 18, "opensl-devel")), None);
        assert_eq!(wrong(&d, &missing(2, 10, 21, "x-lib")), None);

        let d = doc("Name: x\n%build\n%make_buidl\n%{othre}\n");
        let undefined = crate::checks::diagnostics(&d, Some(&Default::default()));
        let names: Vec<Wrong> = undefined.iter().filter_map(|u| wrong(&d, u)).collect();
        let name = |name: &str| Wrong::Macro(name.into());
        assert_eq!(names, [name("make_buidl"), name("othre")]);
    }
}
