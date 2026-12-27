//! The packages a spec builds, and those it depends on, to navigate between
//! the specs of the workspace by package name.

use std::collections::HashMap;

use lsp_types::{Position, Range, Uri};
use tree_sitter::Node;

use crate::document::Document;
use crate::links;
use crate::repos::Package;

/// A name the spec builds: that of a package, or one of its `Provides`.
#[derive(Clone)]
pub struct Built {
    pub name: String,
    pub range: Range,
    /// The version it provides, see `evr`.
    pub version: String,
    /// The package of this name, or providing it.
    pub package: Package,
}

impl Built {
    /// What it is, in Markdown, with `spec`, the path of its spec.
    pub fn describe(&self, spec: &str) -> String {
        let Package { name, evr, summary } = &self.package;
        let provided =
            if self.is_package() { String::new() } else { format!(", provided by `{name}`") };
        let evr = if evr.is_empty() { String::new() } else { format!(" {evr}") };
        let text = format!("`{}`{provided}{evr}, built by `{spec}`\n\n{summary}", self.name);
        text.trim_end().to_string()
    }

    pub fn is_package(&self) -> bool {
        self.name == self.package.name
    }
}

/// A name the spec depends on.
#[derive(Clone)]
pub struct Required {
    pub name: String,
    pub range: Range,
    /// The version it requires, see `evr`.
    pub version: String,
    /// Whether rpm ignores the dependency when no package provides it.
    pub weak: bool,
}

/// The tags whose dependencies rpm ignores when no package provides them.
const WEAK_TAGS: &[&str] =
    &["recommends", "suggests", "supplements", "enhances", "orderwithrequires"];

/// The package names of a spec, with their ranges.
#[derive(Clone)]
pub struct Packages {
    pub uri: Uri,
    /// Those it builds: its `Name`, its subpackages, and its `Provides`.
    pub built: Vec<Built>,
    /// Those it depends on: its other dependency tags, but `Obsoletes` and
    /// `Conflicts`.
    pub required: Vec<Required>,
}

impl Packages {
    /// The packages of `doc`, their macros substituted when they are simple,
    /// like `%{name}-libs`; a name with another macro is left out.
    pub fn of(doc: &Document) -> Self {
        let values = links::macro_values(doc);
        let sure = links::sure_values(doc);
        let main = values.get("name").and_then(|name| links::expand(name, &values, 0));
        let mut packages = Self { uri: doc.uri.clone(), built: Vec::new(), required: Vec::new() };
        let main_package = (
            package(doc, None, main.clone().unwrap_or_default(), &values),
            package_version(doc, None, &sure),
        );
        // The subpackage whose section the walk is in, and the end of this section.
        let mut sub: Option<(usize, (Package, String))> = None;
        let mut cursor = doc.tree.walk();
        let mut visit = true;
        loop {
            let node = cursor.node();
            if visit {
                if node.kind() == "package"
                    && let Some((name, _)) = subpackage(doc, node, main.as_deref(), &values)
                {
                    let package = package(doc, Some(node), name, &values);
                    sub =
                        Some((node.end_byte(), (package, package_version(doc, Some(node), &sure))));
                }
                let current = match &sub {
                    Some((end, package)) if node.start_byte() < *end => package,
                    _ => &main_package,
                };
                packages.add(doc, node, main.as_deref(), current, &values, &sure);
            }
            if visit && cursor.goto_first_child() {
                continue;
            }
            if cursor.goto_next_sibling() {
                visit = true;
            } else if cursor.goto_parent() {
                visit = false;
            } else {
                return packages;
            }
        }
    }

    fn add(
        &mut self,
        doc: &Document,
        node: Node,
        main: Option<&str>,
        (package, version): &(Package, String),
        values: &HashMap<String, String>,
        sure: &HashMap<String, String>,
    ) {
        let expand = |node: Node| links::expand(doc.node_text(node), values, 0);
        match node.kind() {
            "preamble_tag" => {
                let Some(tag) = node.named_child(0).filter(|t| t.kind() == "tag") else { return };
                if doc.node_text(tag).trim_end_matches(':').eq_ignore_ascii_case("name")
                    && let Some(value) = node.child_by_field_name("value")
                    && let Some(name) = expand(value)
                {
                    let range = doc.range(value.byte_range());
                    let version = version.clone();
                    self.built.push(Built { name, range, version, package: package.clone() });
                }
            }
            "package" => {
                if let Some((name, bytes)) = subpackage(doc, node, main, values) {
                    let range = doc.range(bytes);
                    let version = version.clone();
                    self.built.push(Built { name, range, version, package: package.clone() });
                }
            }
            "dependency_tag" => {
                let tag = doc.node_text(node).to_lowercase();
                let tag = tag.trim_end_matches(':');
                if tag.starts_with("obsoletes") || tag.contains("conflicts") {
                    return;
                }
                let Some(parent) = node.parent() else { return };
                let mut cursor = parent.walk();
                for value in parent.children_by_field_name("value", &mut cursor) {
                    let mut names = value.walk();
                    let names: Vec<Node> =
                        value.children_by_field_name("name", &mut names).collect();
                    let (Some(first), Some(last)) = (names.first(), names.last()) else { continue };
                    // With its qualifier, like pkgconfig(glib-2.0).
                    let end = value.child_by_field_name("qualifier").unwrap_or(*last).end_byte();
                    let bytes = first.start_byte()..end;
                    if let Some(name) = links::expand(&doc.text[bytes.clone()], values, 0) {
                        let range = doc.range(bytes);
                        let version = constraint(doc, value, sure);
                        if tag.starts_with("provides") {
                            let package = package.clone();
                            self.built.push(Built { name, range, version, package });
                        } else {
                            let weak = WEAK_TAGS.contains(&tag);
                            self.required.push(Required { name, range, version, weak });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The package name at `position`, and whether it is a dependency.
    pub fn at(&self, position: Position) -> Option<(&str, bool)> {
        let within = |range: &Range| range.start <= position && position <= range.end;
        let built = self.built.iter().find(|b| within(&b.range)).map(|b| (b.name.as_str(), false));
        built.or_else(|| {
            self.required.iter().find(|r| within(&r.range)).map(|r| (r.name.as_str(), true))
        })
    }
}

/// The full name of the subpackage of a `%package` section, and the bytes of
/// its name in the section.
fn subpackage(
    doc: &Document,
    node: Node,
    main: Option<&str>,
    values: &HashMap<String, String>,
) -> Option<(String, std::ops::Range<usize>)> {
    let (name, main) = (node.child_by_field_name("name")?, main?);
    let header = &doc.text[node.start_byte()..name.start_byte()];
    // The name runs to the end of the line, like %{name}-libs, of several nodes.
    let line_end =
        doc.text[name.start_byte()..].find('\n').map_or(doc.text.len(), |i| i + name.start_byte());
    let bytes = name.start_byte()..line_end;
    let sub = links::expand(doc.text[bytes.clone()].trim_end(), values, 0)?;
    let full =
        if header.split_whitespace().any(|w| w == "-n") { sub } else { format!("{main}-{sub}") };
    Some((full, bytes))
}

/// The package `name`, with the tags of its `section`, or else those of the
/// preamble. What the simple macros don't resolve is left out.
fn package(
    doc: &Document,
    section: Option<Node>,
    name: String,
    values: &HashMap<String, String>,
) -> Package {
    let tag = |tag: &str| -> Option<Option<String>> {
        let value = section
            .and_then(|s| section_tag(doc, s, tag))
            .or_else(|| values.get(tag).map(String::as_str))?;
        Some(links::expand(value, values, 0).map(|v| v.trim().to_string()))
    };
    let evr = || -> Option<String> {
        let mut evr = tag("version")??;
        if let Some(release) = tag("release").flatten().filter(|r| !r.is_empty()) {
            evr = format!("{evr}-{release}");
        }
        // Without the epoch it has, the version would be wrong.
        let epoch = tag("epoch").unwrap_or_else(|| Some(String::new()))?;
        Some(if matches!(epoch.as_str(), "" | "0") { evr } else { format!("{epoch}:{evr}") })
    };
    let evr = evr().unwrap_or_default();
    Package { name, evr, summary: tag("summary").flatten().unwrap_or_default() }
}

/// The version that a package provides, from the tags of its `section`, or
/// else those of the preamble.
fn package_version(
    doc: &Document,
    section: Option<Node>,
    sure: &HashMap<String, String>,
) -> String {
    // Empty without the tag, and `None` when it can't be resolved.
    let tag = |name: &str| -> Option<String> {
        let own = section.map(|s| links::version_tags(doc, s, name)).unwrap_or_default();
        let value = match own[..] {
            [] => sure.get(name).map_or("", String::as_str),
            [tag] if tag.parent() == section => doc.node_text(tag.child_by_field_name("value")?),
            _ => return None,
        };
        links::expand_with(value.trim(), sure, 0, None)
    };
    let (Some(epoch), Some(version)) = (tag("epoch"), tag("version").filter(|v| !v.is_empty()))
    else {
        return "= %".to_string();
    };
    let epoch = if epoch.is_empty() { epoch } else { format!("{epoch}:") };
    let release = tag("release").unwrap_or_else(|| "%".to_string());
    let release = if release.is_empty() { release } else { format!("-{release}") };
    format!("= {epoch}{version}{release}")
}

/// The version of the dependency `value`, see `evr`.
fn constraint(doc: &Document, value: Node, sure: &HashMap<String, String>) -> String {
    let mut cursor = value.walk();
    let nodes: Vec<Node> = value.children_by_field_name("version", &mut cursor).collect();
    let [op, first, ..] = nodes[..] else { return String::new() };
    if value.has_error() {
        return "= %".to_string();
    }
    let text = &doc.text[first.start_byte()..nodes[nodes.len() - 1].end_byte()];
    let expand = |text: &str| links::expand_with(text, sure, 0, None);
    // The release often has a %{?dist} that the spec doesn't define.
    let evr = expand(text)
        .or_else(|| Some(format!("{}-%", expand(text.split_once('-')?.0)?)))
        .unwrap_or_else(|| "%".to_string());
    format!("{} {evr}", doc.node_text(op))
}

/// The value of the first `tag` in `node`, in its conditions too.
fn section_tag<'a>(doc: &'a Document, node: Node, tag: &str) -> Option<&'a str> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find_map(|child| {
        if child.kind() != "package_tag" {
            return section_tag(doc, child, tag);
        }
        let name = doc.node_text(child.named_child(0)?);
        let value = child.child_by_field_name("value")?;
        name.trim_end_matches(':').eq_ignore_ascii_case(tag).then(|| doc.node_text(value).trim())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    #[test]
    fn packages_are_those_built_and_required() {
        let d = doc("\
%global subname libs
Name: foo
Provides: foo-compat = 1, pkgconfig(foo)
BuildRequires: bar-devel >= 2, baz, qux-devel, pkgconfig(glib-2.0) >= 2
Obsoletes: old
Requires: %{name}-%{subname} = 1
Requires(post): %{unknown}-x
%package %{subname}
Summary: s
Requires(post): qux
%package -n python3-foo
Summary: p
%package -n %{name}-x
Summary: x
");
        let p = Packages::of(&d);
        assert_eq!(
            p.built.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(),
            ["foo", "foo-compat", "pkgconfig(foo)", "foo-libs", "python3-foo", "foo-x"]
        );
        assert_eq!(
            p.required.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["bar-devel", "baz", "qux-devel", "pkgconfig(glib-2.0)", "foo-libs", "qux"]
        );
        let at = |line, character| p.at(Position::new(line, character));
        assert_eq!(at(3, 17), Some(("bar-devel", true)));
        assert_eq!(at(7, 10), Some(("foo-libs", false)));
        assert_eq!(at(4, 12), None);
    }

    #[test]
    fn an_empty_tag_ends_at_its_line() {
        let p = Packages::of(&doc("\
Name: foo
Requires(postun):\x20
Requires: a = 1
Provides:
Requires: b
"));
        assert_eq!(p.built.len(), 1);
        let required: Vec<(u32, &str, &str)> = p
            .required
            .iter()
            .map(|r| (r.range.start.line, r.name.as_str(), r.version.as_str()))
            .collect();
        assert_eq!(required, [(2, "a", "= 1"), (4, "b", "")]);
    }

    #[test]
    fn versions_are_those_specls_is_sure_of() {
        let versions = |text: &str| -> (Vec<String>, Vec<String>) {
            let p = Packages::of(&doc(text));
            (
                p.built.into_iter().map(|b| format!("{} {}", b.name, b.version)).collect(),
                p.required.into_iter().map(|r| format!("{} {}", r.name, r.version)).collect(),
            )
        };
        let (built, required) = versions(
            "\
%global api 3
%if 0%{?rhel}
%global old 1
%endif
Name: foo
Epoch: 1
Version: 2.%{api}
Release: 4%{?dist}
Provides: bar, baz = %{version}, pkgconfig(foo) = 5
Requires: a, b >= 1:2.0-3, c = %{version}-%{release}, d < %{old}, pkgconfig(e) >= 1.2~rc1
Requires: f = %{epoch}:%{version}, g = %{?epoch:%{epoch}:}%{version}, h = 1.2^git3+x, i == 1
%package libs
Summary: l
",
        );
        assert_eq!(
            built,
            ["foo = 1:2.3-%", "bar ", "baz = 2.3", "pkgconfig(foo) = 5", "foo-libs = 1:2.3-%"]
        );
        assert_eq!(
            required,
            [
                "a ",
                "b >= 1:2.0-3",
                "c = 2.3-%",
                "d < %",
                "pkgconfig(e) >= 1.2~rc1",
                "f = 1:2.3",
                "g = %",
                "h = 1.2^git3+x",
                "i == 1",
            ]
        );
        // %{version} is the one of the last package that sets it.
        let (built, required) = versions(
            "\
Name: foo
Version: 1
Release: 2
%package libs
Version: 3
Requires: a = %{version}
%package data
%if 1
Epoch: 1
%endif
",
        );
        assert_eq!(built, ["foo = %", "foo-libs = %", "foo-data = %"]);
        assert_eq!(required, ["a = %"]);
    }

    #[test]
    fn built_packages_are_described_from_their_tags() {
        let d = doc("\
%global stable 1.42
Name: foo
Version: 2
Release: 3%{?dist}
Summary: The foo
Provides: foo-compat = 1
%package libs
Summary: Libraries of %{name}
Version: %{stable}
Provides: pkgconfig(foo)
%package tools
Version: %(date)
Summary: Tools
%description
d
%package -n bar
Epoch: 1
%if 1
Summary: Bar
%endif
");
        let described: Vec<String> =
            Packages::of(&d).built.iter().map(|b| b.describe("foo.spec")).collect();
        assert_eq!(
            described,
            [
                "`foo` 2-3, built by `foo.spec`\n\nThe foo",
                "`foo-compat`, provided by `foo` 2-3, built by `foo.spec`\n\nThe foo",
                "`foo-libs` 1.42-3, built by `foo.spec`\n\nLibraries of foo",
                "`pkgconfig(foo)`, provided by `foo-libs` 1.42-3, built by `foo.spec`\n\nLibraries of foo",
                "`foo-tools`, built by `foo.spec`\n\nTools",
                "`bar` 1:2-3, built by `foo.spec`\n\nBar",
            ]
        );
    }
}
