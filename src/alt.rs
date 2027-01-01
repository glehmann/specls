//! The syntax that only the rpm of ALT Linux reads, like `%if_with x` and
//! `BuildRequires(pre):`. The parser accepts it in all the specs.

use lsp_types::{Diagnostic, Range};

use crate::checks::warning;
use crate::document::Document;
use crate::macros;
use crate::sysmacros::Rpm;

pub const ALT_ONLY: &str = "alt-linux-only";

/// Whether the specs may have the syntax of ALT Linux.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Syntax {
    /// In the specs of ALT Linux, and on ALT Linux.
    #[default]
    Auto,
    Accept,
    Reject,
}

impl Syntax {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "auto" => Self::Auto,
            "accept" => Self::Accept,
            "reject" => Self::Reject,
            _ => return None,
        })
    }

    fn accepts(self, doc: &Document, rpm: Option<&Rpm>) -> bool {
        match self {
            Self::Accept => true,
            Self::Reject => false,
            Self::Auto => {
                let vendor = rpm.and_then(|rpm| rpm.macros.get("_vendor")?.as_deref());
                vendor == Some("alt") || is_alt(&doc.text)
            }
        }
    }
}

/// Whether the release of a spec is one of ALT Linux, like `alt1`, in its tag
/// or in an entry of its changelog, as the tag may hold macros only.
fn is_alt(text: &str) -> bool {
    text.lines().zip(crate::warnings::sections(text)).any(|(line, (section, _))| {
        if section == "changelog" {
            let release = line.trim_end().rsplit(['-', ' ']).next().unwrap_or_default();
            return line.starts_with('*') && release.starts_with("alt");
        }
        line.split_once(':').is_some_and(|(tag, value)| {
            tag.trim().eq_ignore_ascii_case("release") && value.trim_start().starts_with("alt")
        })
    })
}

/// The syntax of ALT Linux in `doc`, when `syntax` doesn't accept it there.
/// rpm doesn't read the tags of the `inactive` branches, but the conditionals
/// unknown to it leave their `%endif` alone there too.
pub fn diagnostics(
    doc: &Document,
    syntax: Syntax,
    rpm: Option<&Rpm>,
    inactive: &[Range],
) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    for node in macros::nodes(doc) {
        let (bytes, shown) = match node.kind() {
            "if_statement" => {
                let Some(keyword) = node.child(0) else { continue };
                let text = doc.node_text(keyword).trim();
                // openSUSE has %ifpython2 and %ifpython3.
                if text == "%if" || text.starts_with("%ifpython") {
                    continue;
                }
                (keyword.byte_range(), text)
            }
            "qualifier" => {
                let Some(tag) = node.parent().filter(|p| p.kind() == "dependency_tag") else {
                    continue;
                };
                let text = doc.node_text(tag);
                let build = text.get(..13).is_some_and(|t| t.eq_ignore_ascii_case("BuildRequires"));
                // Once for the tag, whatever its qualifiers.
                let first = tag.named_child(0) == Some(node);
                if !(build && first || doc.node_text(node) == "Pre" && !build) {
                    continue;
                }
                let range = doc.range(tag.byte_range());
                if inactive.iter().any(|i| i.start <= range.start && range.end <= i.end) {
                    continue;
                }
                (tag.byte_range(), text.trim_end_matches(':').trim_end())
            }
            _ => continue,
        };
        let details = format!("`{shown}`: only the rpm of ALT Linux reads it");
        found.push(warning(doc.range(bytes), ALT_ONLY, &details));
    }
    if found.is_empty() || syntax.accepts(doc, rpm) { Vec::new() } else { found }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    fn found(text: &str, syntax: Syntax, vendor: &str) -> Vec<(u32, String)> {
        let rpm = Rpm {
            macros: [("_vendor".to_string(), Some(vendor.to_string()))].into(),
            ..Default::default()
        };
        diagnostics(&doc(text), syntax, Some(&rpm), &[])
            .into_iter()
            .map(|d| {
                let shown = d.message.split('`').nth(1).unwrap_or_default().to_string();
                (d.range.start.line, shown)
            })
            .collect()
    }

    const SPEC: &str = "\
Name: x
Release: 1
BuildRequires(pre): a
BuildRequires(build,install): b
Requires(pre,Pre): c
%if_with x
%if 1
%endif
%endif
%ifver_gteq %version 2
%endif
%ifpython2
%endif
%ifarch x86_64
%endif
Requires(post): d
";

    #[test]
    fn the_syntax_of_alt_is_reported() {
        let expected = [
            (2, "BuildRequires(pre)"),
            (3, "BuildRequires(build,install)"),
            (4, "Requires(pre,Pre)"),
            (5, "%if_with"),
            (9, "%ifver_gteq"),
        ]
        .map(|(line, shown)| (line, shown.to_string()));
        assert_eq!(found(SPEC, Syntax::Auto, "redhat"), expected);
        assert!(found(SPEC, Syntax::Accept, "redhat").is_empty());
        assert!(found(SPEC, Syntax::Auto, "alt").is_empty());
        assert_eq!(found(SPEC, Syntax::Reject, "alt"), expected);
    }

    #[test]
    fn the_specs_of_alt_are_detected() {
        let changelog = |entry: &str| format!("{SPEC}%changelog\n{entry}\n- Fix\n");
        for alt in [
            SPEC.replace("Release: 1", "Release: alt1"),
            SPEC.replace("Release: 1", "release : alt0.5"),
            changelog("* Mon Jan 01 2024 A <a@b> 1:1.0-alt1"),
            changelog("* Mon Jan 01 2024 A %version-%release\n- a\n\n* Sun Jan 01 2023 A 1.0-alt1"),
        ] {
            assert!(found(&alt, Syntax::Auto, "redhat").is_empty(), "{alt}");
            assert!(!found(&alt, Syntax::Reject, "redhat").is_empty());
        }
        let other = changelog("* Mon Jan 01 2024 A <alt@b> - 1.0-2\n- 1.0-alt1");
        assert!(!found(&other, Syntax::Auto, "redhat").is_empty());
    }

    #[test]
    fn the_tags_rpm_skips_are_not_reported() {
        let d = doc("Name: x\n%if 0\nBuildRequires(pre): a\n%if_with b\n%endif\n%endif\n");
        let skipped = Range::new(lsp_types::Position::new(1, 0), lsp_types::Position::new(5, 0));
        let lines: Vec<u32> = diagnostics(&d, Syntax::Auto, None, &[skipped])
            .iter()
            .map(|d| d.range.start.line)
            .collect();
        assert_eq!(lines, [3]);
    }
}
