//! The dependencies between the specs of the workspace, as a call hierarchy:
//! a spec calls those that build the packages it requires. An item is a spec,
//! by its main package, or another package it builds, whose callers are only
//! those that require it.

use lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, CallHierarchyOutgoingCall, Position, Range,
    SymbolKind, Uri,
};

use crate::links;
use crate::packages::Packages;

/// The item of the package `name` that `spec` builds, or of the spec itself.
fn item(spec: &Packages, name: Option<&str>) -> CallHierarchyItem {
    let main = spec.built.iter().find(|b| b.name == b.package.name);
    let built = name.and_then(|name| spec.built.iter().find(|b| b.name == name)).or(main);
    let file = links::uri_path(&spec.uri)
        .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let range = built.map(|b| b.range).unwrap_or_default();
    CallHierarchyItem {
        name: built.map_or_else(|| file.clone(), |b| b.name.clone()),
        kind: SymbolKind::PACKAGE,
        tags: None,
        detail: Some(file),
        uri: spec.uri.clone(),
        range,
        selection_range: range,
        data: None,
    }
}

fn same(a: &Uri, b: &Uri) -> bool {
    links::uri_path(a) == links::uri_path(b)
}

/// The items of the package under the cursor: the one the spec `uri` builds
/// there, or the specs of the workspace that build the dependency there. The
/// spec itself anywhere else.
pub fn prepare(specs: &[Packages], uri: &Uri, position: Position) -> Vec<CallHierarchyItem> {
    let Some(spec) = specs.iter().find(|s| same(&s.uri, uri)) else { return Vec::new() };
    match spec.at(position) {
        Some((name, true)) => specs
            .iter()
            .filter(|s| s.built.iter().any(|b| b.name == name))
            .map(|s| item(s, Some(name)))
            .collect(),
        at => vec![item(spec, at.map(|(name, _)| name))],
    }
}

/// The specs that require the package of `callee`, or any of the packages of
/// its spec when it is the main one.
pub fn incoming(specs: &[Packages], callee: &CallHierarchyItem) -> Vec<CallHierarchyIncomingCall> {
    let Some(spec) = specs.iter().find(|s| same(&s.uri, &callee.uri)) else { return Vec::new() };
    let whole = item(spec, None).name == callee.name;
    let wanted = |name: &str| {
        if whole { spec.built.iter().any(|b| b.name == name) } else { name == callee.name }
    };
    specs
        .iter()
        .filter(|s| !same(&s.uri, &spec.uri))
        .filter_map(|s| {
            let from_ranges = ranges(s, wanted);
            (!from_ranges.is_empty())
                .then(|| CallHierarchyIncomingCall { from: item(s, None), from_ranges })
        })
        .collect()
}

/// The specs that build the packages required by the spec of `caller`.
pub fn outgoing(specs: &[Packages], caller: &CallHierarchyItem) -> Vec<CallHierarchyOutgoingCall> {
    let Some(spec) = specs.iter().find(|s| same(&s.uri, &caller.uri)) else { return Vec::new() };
    specs
        .iter()
        .filter(|s| !same(&s.uri, &spec.uri))
        .filter_map(|s| {
            let from_ranges = ranges(spec, |name| s.built.iter().any(|b| b.name == name));
            (!from_ranges.is_empty())
                .then(|| CallHierarchyOutgoingCall { to: item(s, None), from_ranges })
        })
        .collect()
}

/// Where `spec` requires the packages `wanted`.
fn ranges(spec: &Packages, wanted: impl Fn(&str) -> bool) -> Vec<Range> {
    spec.required.iter().filter(|r| wanted(&r.name)).map(|r| r.range).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, tests::parser};

    #[test]
    fn specs_call_those_building_what_they_require() {
        let spec = |name: &str, text: &str| {
            let uri = format!("file:///c:/w/{name}.spec").parse().unwrap();
            Packages::of(&Document::new(&mut parser(), uri, 1, text.into()).unwrap())
        };
        let specs = [
            spec("lib", "Name: lib\nVersion: 1\n%package devel\nSummary: d\nRequires: lib\n"),
            spec("tool", "Name: tool\nBuildRequires: gcc, lib-devel\nRequires: lib\n"),
            spec("app", "Name: app\nBuildRequires: tool\nRequires: lib\n"),
        ];
        let names = |items: Vec<CallHierarchyItem>| -> Vec<String> {
            items.into_iter().map(|i| i.name).collect()
        };
        let at = |spec: usize, line, character| {
            prepare(&specs, &specs[spec].uri, Position::new(line, character))
        };
        let callers = |item: &CallHierarchyItem| {
            names(incoming(&specs, item).into_iter().map(|c| c.from).collect())
        };
        // The spec by its name, or by any other line.
        assert_eq!(names(at(0, 0, 7)), ["lib"]);
        assert_eq!(names(at(0, 1, 0)), ["lib"]);
        assert_eq!(callers(&at(0, 0, 7)[0]), ["tool", "app"]);
        // A subpackage, and a dependency on it.
        assert_eq!(names(at(0, 2, 10)), ["lib-devel"]);
        assert_eq!(callers(&at(0, 2, 10)[0]), ["tool"]);
        assert_eq!(at(1, 1, 22), at(0, 2, 10));
        // Nothing for a package of the repositories.
        assert!(at(1, 1, 16).is_empty());
        // The next levels.
        assert_eq!(callers(&at(1, 0, 7)[0]), ["app"]);
        let calls = outgoing(&specs, &at(1, 0, 7)[0]);
        assert_eq!(calls[0].from_ranges.len(), 2);
        assert_eq!(names(calls.into_iter().map(|c| c.to).collect()), ["lib"]);
        assert!(outgoing(&specs, &at(0, 0, 7)[0]).is_empty());
    }
}
