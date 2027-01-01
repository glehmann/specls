//! The warnings rpm gives as it parses a spec, which rpmlint and rpmcrab
//! report as `specfile-warning`, as rpm parses the spec for them. specls
//! finds them on its own when no linter runs, or when the linter fails.

use std::collections::HashMap;
use std::ops::Range as Bytes;

use lsp_types::{Diagnostic, Range};
use tree_sitter::Node;

use crate::checks::warning;
use crate::document::Document;
use crate::duplicates::always_with;
use crate::links;
use crate::sysmacros::Rpm;

pub const SECOND_TAG: &str = "second-tag";
pub const PREREQ: &str = "prereq-use";
pub const BUILDPREREQ: &str = "buildprereq-use";
pub const UNVERSIONED_OBSOLETES: &str = "unversioned-explicit-obsoletes";
pub const GREATER_OBSOLETES: &str = "obsoletes-greater-than";
pub const MULTIPLE_FILES: &str = "multiple-files-sections";
pub const BOGUS_DATE: &str = "bogus-changelog-date";
pub const MACRO_IN_COMMENT: &str = "macro-in-comment";

/// The tags rpm warns of when a package gives them twice, in lowercase, and
/// their names in its warning. `SourceLicense` is the `License` of the source
/// package.
const SINGLE_TAGS: &[(&str, &str)] = &[
    ("summary", "Summary"),
    ("group", "Group"),
    ("distribution", "Distribution"),
    ("vendor", "Vendor"),
    ("license", "License"),
    ("packager", "Packager"),
    ("sourcelicense", "License"),
];

/// The sections of a spec, of which those of [`STRIPPED`] have rpm drop their
/// comments, after it expands their macros.
const SECTIONS: &[&str] = &[
    "package",
    "description",
    "prep",
    "build",
    "install",
    "check",
    "clean",
    "conf",
    "generate_buildrequires",
    "files",
    "changelog",
    "pre",
    "post",
    "preun",
    "postun",
    "pretrans",
    "posttrans",
    "preuntrans",
    "postuntrans",
    "verifyscript",
    "trigger",
    "triggerprein",
    "triggerin",
    "triggerun",
    "triggerpostun",
    "filetriggerin",
    "filetriggerun",
    "filetriggerpostun",
    "transfiletriggerin",
    "transfiletriggerun",
    "transfiletriggerpostun",
    "sepolicy",
    "patchlist",
    "sourcelist",
];
const STRIPPED: &[&str] = &["", "package", "description", "files", "changelog"];

/// rpm's parse warnings of `doc`, the macros of its comments checked against
/// those of `rpm`, when known, and its changelog read as far as rpm reads it.
pub fn diagnostics(doc: &Document, rpm: Option<&Rpm>) -> Vec<Diagnostic> {
    let values = links::macro_values(doc);
    let sections = sections(&doc.text);
    let mut found = Vec::new();
    let mut tags: HashMap<(Option<usize>, &str, &str), Vec<Node>> = HashMap::new();
    let mut files: HashMap<String, Vec<Node>> = HashMap::new();
    let mut headers = Vec::new();
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        let node = cursor.node();
        let parent = node.parent().unwrap_or(node);
        match node.kind() {
            _ if !visit => {}
            "tag" if parent.child_by_field_name("value").is_some() => {
                let text = doc.node_text(node).to_lowercase();
                let name = text.split(['(', ':']).next().unwrap_or_default().trim();
                // The package of a tag is that of the header above it, even when a
                // conditional holds the header.
                let (section, header) = sections[node.start_position().row];
                let package = (section == "package").then_some(header);
                if let Some(&(tag, shown)) = SINGLE_TAGS.iter().find(|(t, _)| *t == name)
                    && ["", "package"].contains(&section)
                {
                    let package = package.filter(|_| tag != "sourcelicense");
                    let locale =
                        node.child_by_field_name("locale").map_or("", |l| doc.node_text(l));
                    let seen = tags.entry((package, shown, locale)).or_default();
                    if seen.iter().any(|first| always_with(*first, node)) {
                        found.push(warning(line_range(doc, node), SECOND_TAG, shown));
                    }
                    seen.push(node);
                }
            }
            "dependency_tag" => found.extend(dependencies(doc, node)),
            "files" => {
                let package = files_package(doc.line(node.start_position().row), &values);
                let seen = files.entry(package.clone()).or_default();
                if seen.iter().any(|first| always_with(*first, node)) {
                    found.push(warning(line_range(doc, node), MULTIPLE_FILES, &package));
                }
                seen.push(node);
            }
            "changelog_header" => headers.push(node),
            _ => {}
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
    found.extend(dates(doc, &headers, rpm));
    found.extend(comments(doc, &sections, rpm));
    found
}

/// The range of the line `node` starts on, from `node`.
fn line_range(doc: &Document, node: Node) -> Range {
    let start = node.start_byte();
    let line = doc.line(node.start_position().row);
    doc.range(start..start + line.len() - node.start_position().column)
}

/// The deprecated tags, and the Obsoletes without a version or with `>`.
fn dependencies(doc: &Document, node: Node) -> Vec<Diagnostic> {
    let tag = doc.node_text(node).to_lowercase();
    let line = line_range(doc, node);
    let mut found = Vec::new();
    if tag.starts_with("buildprereq") {
        found.push(warning(line, BUILDPREREQ, doc.line(line.start.line as usize).trim()));
    } else if tag.starts_with("prereq") {
        found.push(warning(line, PREREQ, doc.line(line.start.line as usize).trim()));
    }
    if !tag.starts_with("obsoletes") {
        return found;
    }
    let parent = node.parent().unwrap_or(node);
    let mut cursor = parent.walk();
    for value in parent.children_by_field_name("value", &mut cursor).filter(Node::is_named) {
        let range = doc.range(value.byte_range());
        let text = doc.node_text(value);
        match value.kind() {
            "dependency" => found.push(warning(range, UNVERSIONED_OBSOLETES, text)),
            "version_dependency" => {
                let mut cursor = value.walk();
                let mut operators = value.children_by_field_name("version", &mut cursor);
                if operators.any(|o| doc.node_text(o).contains('>')) {
                    found.push(warning(range, GREATER_OBSOLETES, text));
                }
            }
            _ => {}
        }
    }
    found
}

/// The package of the header of a `%files`, `line`, by its full name.
fn files_package(line: &str, values: &HashMap<String, String>) -> String {
    let mut words = line.split_whitespace().skip(1);
    let (mut name, mut own) = (None, false);
    while let Some(word) = words.next() {
        match word {
            "-n" => own = true,
            "-f" => {
                words.next();
            }
            _ if word.starts_with('-') => {}
            _ => name = Some(word),
        }
    }
    let expand = |text: &str| links::expand(text, values, 0).unwrap_or_else(|| text.into());
    let main = values.get("name").map_or("%{name}".into(), |n| expand(n));
    match name {
        Some(name) if own => expand(name),
        Some(name) => format!("{main}-{}", expand(name)),
        None => main,
    }
}

/// The line of the `%changelog` header.
pub fn changelog(doc: &Document) -> Option<usize> {
    (0..doc.line_count()).find(|&i| doc.line(i).trim_end().eq_ignore_ascii_case("%changelog"))
}

/// The section of each line of `text`, like `build` in lowercase, with the line of its
/// header, and `""` for the preamble.
pub fn sections(text: &str) -> Vec<(&'static str, usize)> {
    let mut section = ("", 0);
    let mut found: Vec<(&str, usize)> = text
        .split('\n')
        .enumerate()
        .map(|(row, line)| {
            if let Some(rest) = line.strip_prefix('%') {
                let word = rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next();
                if let Some(&known) =
                    SECTIONS.iter().find(|s| word.is_some_and(|w| w.eq_ignore_ascii_case(s)))
                {
                    section = (known, row);
                }
            }
            section
        })
        .collect();
    found.push(section);
    found
}

/// The comments where rpm expands a macro, as it does in the preamble and the
/// sections it drops the comments of. A macro of the spec is defined below
/// its definition only. In `%files`, `%license` stays as it is.
fn comments(doc: &Document, sections: &[(&str, usize)], rpm: Option<&Rpm>) -> Vec<Diagnostic> {
    let mut spec: HashMap<String, usize> = HashMap::new();
    for o in crate::macros::occurrences(doc).into_iter().filter(|o| o.definition) {
        let at = spec.entry(o.name).or_insert(o.bytes.start);
        *at = (*at).min(o.bytes.start);
    }
    let mut found = Vec::new();
    let (mut offset, mut continued) = (0, false);
    for (row, line) in doc.text.split('\n').enumerate() {
        let start = offset;
        offset += line.len() + 1;
        let comment = !continued && line.trim_start().starts_with('#');
        continued = line.ends_with('\\');
        let section = sections[row].0;
        if !comment || !STRIPPED.contains(&section) {
            continue;
        }
        let defined = |name: &str, braced: bool| {
            (braced || section != "files" || name != "license")
                && (rpm.is_some_and(|rpm| rpm.macros.contains_key(name))
                    || spec.get(name).is_some_and(|at| *at < start)
                    || links::TAG_MACROS.contains(&name)
                    || crate::checks::defined_by_rpmbuild(name))
        };
        if let Some(bytes) = expanded(line, &defined) {
            let at = doc.range(start + bytes.start..start + bytes.end);
            found.push(warning(at, MACRO_IN_COMMENT, &line[bytes]));
        }
    }
    found
}

/// The first macro of the comment `text` that rpm expands: those that are
/// `defined`, braced or not, the conditional ones, like `%{?foo}`, and `%(…)`
/// and `%[…]`.
fn expanded(text: &str, defined: &dyn Fn(&str, bool) -> bool) -> Option<Bytes<usize>> {
    let name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(at) = text[i..].find('%').map(|at| i + at) {
        let rest = &text[at + 1..];
        i = at + 1;
        match bytes.get(at + 1) {
            Some(b'%') => i += 1,
            Some(&open @ (b'{' | b'(' | b'[')) => {
                let close = match open {
                    b'{' => b'}',
                    b'(' => b')',
                    _ => b']',
                };
                let mut depth = 0;
                let end = rest
                    .bytes()
                    .position(|b| {
                        depth += i32::from(b == open) - i32::from(b == close);
                        depth == 0
                    })
                    .map_or(text.len(), |end| at + 2 + end);
                let inner = &rest[1..];
                let word: String =
                    inner.trim_start_matches(['?', '!']).chars().take_while(|&c| name(c)).collect();
                if open != b'{' || inner.starts_with(['?', '!']) || defined(&word, true) {
                    return Some(at..end);
                }
            }
            Some(_) => {
                let word: String =
                    rest.chars().take_while(|&c| name(c) || matches!(c, '?' | '!')).collect();
                if word.starts_with(['?', '!']) || (!word.is_empty() && defined(&word, false)) {
                    return Some(at..at + 1 + word.len());
                }
            }
            None => {}
        }
    }
    None
}

/// The bogus dates of the changelog entries of `headers`, read as far as rpm
/// reads them: up to an entry older than `%_changelog_trimage` before the
/// first, like two years on Fedora, or an entry it fails to read.
fn dates(doc: &Document, headers: &[Node], rpm: Option<&Rpm>) -> Vec<Diagnostic> {
    let trimage = rpm
        .and_then(|rpm| rpm.macros.get("_changelog_trimage")?.as_deref().and_then(seconds))
        .unwrap_or(0);
    let mut found = Vec::new();
    let mut limit = None;
    for header in headers {
        let date = doc.node_text(*header).trim_start().trim_start_matches('*');
        let Some((time, bogus)) = read_date(date) else { break };
        if bogus {
            let words: Vec<&str> = date.split_whitespace().collect();
            let date = words[..date_words(&words)].join(" ");
            found.push(warning(line_range(doc, *header), BOGUS_DATE, &date));
        }
        if trimage > 0 && time < *limit.get_or_insert(time - trimage) {
            break;
        }
    }
    found
}

/// The seconds of a duration like `%{expr:2*365*24*60*60}`, or `63072000`.
fn seconds(value: &str) -> Option<i64> {
    let value = value.trim();
    let value = value.strip_prefix("%{expr:").and_then(|v| v.strip_suffix('}')).unwrap_or(value);
    value.split('*').map(|n| n.trim().parse::<i64>().ok()).product()
}

/// The number of words of the date of a changelog entry: 6 in the extended
/// format, with a time and a time zone, like `Thu Oct  6 06:48:39 CEST 2016`,
/// else 4, like `Thu Oct 6 2016`.
fn date_words(words: &[&str]) -> usize {
    if words.get(3).is_some_and(|w| w.contains(':')) { 6 } else { 4 }
}

/// The time of the date that starts `text`, in seconds since 1970, and
/// whether it is bogus: its day of the week is not that of its date, or its
/// day is not in its month, like `Feb 29` of a year that is not a leap one.
/// None when rpm fails to read it, which is an error.
fn read_date(text: &str) -> Option<(i64, bool)> {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const LENGTHS: [i64; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let words: Vec<&str> = text.split_whitespace().collect();
    let weekday = DAYS.iter().position(|d| Some(d) == words.first())?;
    let month = MONTHS.iter().position(|m| Some(m) == words.get(1))?;
    let day: i64 = words.get(2)?.parse().ok()?;
    let year: i64 = words.get(date_words(&words) - 1)?.parse().ok()?;
    if !(0..=LENGTHS[month]).contains(&day) || !(1990..3000).contains(&year) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let length = if month == 1 && !leap { 28 } else { LENGTHS[month] };
    let days = days_from_civil(year, month as i64 + 1) + day - 1;
    let bogus = day == 0 || day > length || (days + 4).rem_euclid(7) as usize != weekday;
    Some((days * 86400 + 12 * 3600, bogus))
}

/// The days from 1970-01-01 to the first day of a month, by Howard Hinnant's
/// method.
fn days_from_civil(year: i64, month: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5;
    era * 146097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(u32, String)> {
        let macros = [
            ("_bindir", None),
            ("global", None),
            ("_changelog_trimage", Some("%{expr:365*24*60*60}")),
        ];
        let rpm = Rpm {
            macros: macros.map(|(n, v)| (n.into(), v.map(Into::into))).into(),
            ..Default::default()
        };
        diagnostics(&crate::document::tests::doc(text), Some(&rpm))
            .into_iter()
            .map(|d| (d.range.start.line, d.message))
            .collect()
    }

    #[test]
    fn section_names_may_have_capitals() {
        let text = "Name: x\n%Package libs\n%BUILD\n%Buildfoo\n%trigger -- a";
        assert_eq!(
            sections(text),
            [("", 0), ("package", 1), ("build", 2), ("build", 2), ("trigger", 4), ("trigger", 4)]
        );
    }

    #[test]
    fn repeated_tags_are_second_ones() {
        let text = "Name: foo\nSummary: a\nSummary(de): b\nSummary: c\n%if 0\nLicense: x\n%else\nLicense: y\n%endif\n%package libs\nSummary: l\nSummary: m\n%if 1\n%package -n a\n%else\n%package -n b\n%endif\nSummary: n\n";
        assert_eq!(
            found(text),
            [(3, "second-tag Summary".into()), (11, "second-tag Summary".into())]
        );
    }

    #[test]
    fn deprecated_tags_and_obsoletes_are_reported() {
        let text = "Name: foo\nPreReq: a\nBuildPrereq: b\nObsoletes: c, d >= 1, e < 2\n";
        assert_eq!(
            found(text),
            [
                (1, "prereq-use PreReq: a".into()),
                (2, "buildprereq-use BuildPrereq: b".into()),
                (3, "unversioned-explicit-obsoletes c".into()),
                (3, "obsoletes-greater-than d >= 1".into()),
            ]
        );
    }

    #[test]
    fn a_package_has_one_files_section() {
        let text = "Name: foo\n%package -n bar\nSummary: b\n%files\n/a\n%files -n bar\n/b\n%files -f list\n/c\n%if 1\n%files -n baz\n%else\n%files -n baz\n%endif\n%files libs\n%files -n foo-libs\n";
        assert_eq!(
            found(text),
            [
                (7, "multiple-files-sections foo".into()),
                (15, "multiple-files-sections foo-libs".into())
            ]
        );
    }

    #[test]
    fn changelog_dates_are_those_of_their_weekday() {
        let bogus = |text| read_date(text).map(|(_, bogus)| bogus);
        assert_eq!(bogus("Mon Jan 01 2024 A <a@b> - 1-1"), Some(false));
        assert_eq!(bogus("Tue Jan 01 2024 A <a@b> - 1-1"), Some(true));
        assert_eq!(bogus("Wed Mar 01 2000 A"), Some(false));
        assert_eq!(bogus("Thu Feb 29 2023 A"), Some(true));
        assert_eq!(bogus("Thu Oct  6 06:48:39 CEST 2016 A"), Some(false));
        assert_eq!(bogus("Mon Feb 30 2024 A"), None);
        assert_eq!(bogus("Monday Jan 01 2024 A"), None);
        // rpm stops after the first entry older than a year before the first.
        let text = "Name: foo\n%changelog\n* Tue Jan 01 2024 A - 4\n- x\n\n* Mon Jan 02 2023 A - 3\n- x\n\n* Tue Jan 01 2022 A - 2\n- x\n\n* Tue Jan 01 2021 A - 1\n- x\n";
        assert_eq!(
            found(text),
            [
                (2, "bogus-changelog-date Tue Jan 01 2024".into()),
                (8, "bogus-changelog-date Tue Jan 01 2022".into())
            ]
        );
    }

    #[test]
    fn macros_rpm_expands_in_comments_are_reported() {
        let text = "Name: foo\n# %%name %nosuchmacro %{nosuchmacro}\n# %{?bar} x\n  # %global foo 1\n# in %_bindir and %foo\n%dnl %{name}\n%description\n# %{name}\n%build\n# %{name}\n%files\n#%license COPYING\n# %(date)\n";
        assert_eq!(
            found(text),
            [
                (2, "macro-in-comment %{?bar}".into()),
                (3, "macro-in-comment %global".into()),
                (4, "macro-in-comment %_bindir".into()),
                (7, "macro-in-comment %{name}".into()),
                (12, "macro-in-comment %(date)".into()),
            ]
        );
    }
}
