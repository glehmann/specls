//! Code actions: fix or suppress a finding of the linter, remove the unused
//! macros and the duplicates, replace the old names of licenses, declare the patch files, add a changelog entry,
//! bump the release, and show the spec as rpm sees it.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic, NumberOrString, Position, Range,
    TextEdit, WorkspaceEdit,
};

use crate::document::Document;
use crate::{leftovers, links};

/// The actions on `range` of `doc`, the findings suppressed in `rpmlintrc` when given,
/// and the bump of the release with `bump`. The unused macros, the
/// duplicates and the lines rpm no longer needs are removed only when `current`, the findings of the text of
/// `doc`, has them: the editor moves the findings it holds with the text
/// changed since, and one could be on a line that is no duplicate anymore.
pub fn actions(
    doc: &Document,
    range: Range,
    diagnostics: &[Diagnostic],
    rpmlintrc: Option<&Path>,
    bump: bool,
    current: &[Diagnostic],
) -> Vec<CodeActionOrCommand> {
    let found = |d: &Diagnostic| {
        current.iter().any(|c| (&c.range, &c.code, &c.message) == (&d.range, &d.code, &d.message))
    };
    let removed = diagnostics.iter().filter(|d| found(d));
    let mut actions: Vec<CodeActionOrCommand> = diagnostics
        .iter()
        .filter_map(|d| fix(doc, d))
        .chain(removed.clone().filter_map(|d| remove_unused(doc, d)))
        .chain(removed.clone().filter_map(|d| remove_duplicate(doc, d)))
        .chain(removed.filter_map(|d| remove_leftover(doc, d)))
        .chain(diagnostics.iter().filter_map(|d| shellcheck_fix(doc, d, current)))
        .chain(diagnostics.iter().filter_map(|d| suppress(doc, d, rpmlintrc)))
        .map(CodeActionOrCommand::CodeAction)
        .collect();
    actions.extend(replace_licenses(doc, range).map(CodeActionOrCommand::CodeAction));
    actions.extend(fix_all(doc, current).map(CodeActionOrCommand::CodeAction));
    actions.extend(sort_dependencies(doc, range).map(CodeActionOrCommand::CodeAction));
    actions.extend(declare_patches(doc).map(CodeActionOrCommand::CodeAction));
    let (date, packager) = (today(), packager(doc));
    actions.extend(changelog_entry(doc, &date, &packager).map(CodeActionOrCommand::CodeAction));
    if bump {
        actions.extend(bump_release(doc, &date, &packager).map(CodeActionOrCommand::CodeAction));
    }
    let title = "Show the spec as rpm sees it".to_string();
    let arguments = vec![serde_json::Value::String(doc.uri.as_str().into())];
    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
        title: title.clone(),
        kind: Some(CodeActionKind::SOURCE),
        command: Some(lsp_types::Command::new(title, PREPROCESS.into(), Some(arguments))),
        ..Default::default()
    }));
    actions
}

/// The command showing the spec as rpm sees it, after `rpmspec -P`.
pub const PREPROCESS: &str = "specls.preprocess";

/// Fix a finding of the linter, or the same one of specls without it, on its
/// line, when the line still holds what it is about: the findings come after
/// the changes of the buffer.
fn fix(doc: &Document, diagnostic: &Diagnostic) -> Option<CodeAction> {
    if !matches!(diagnostic.source.as_deref(), Some("rpmcrab" | "rpmlint" | "specls")) {
        return None;
    }
    let Some(NumberOrString::String(check)) = &diagnostic.code else { return None };
    let details = diagnostic.message.strip_prefix(check.as_str()).unwrap_or_default().trim();
    let line = doc.line(diagnostic.range.start.line as usize);
    let (title, edits) = match check.as_str() {
        "macro-in-%changelog" | "macro-in-comment" if details.starts_with('%') => {
            let edits = unescaped(line, details).into_iter().map(|i| (i..i, "%".into())).collect();
            (format!("Escape {details} as %{details}"), edits)
        }
        "setup-not-quiet" => {
            let end = line.find("%setup")? + "%setup".len();
            ("Add -q to %setup".into(), vec![(end..end, " -q".into())])
        }
        "patch-macro-old-format" => ("Write %patch -P N".into(), old_patches(line)),
        "deprecated-grep" => {
            ("Replace egrep and fgrep with grep -E and grep -F".into(), greps(line))
        }
        "buildprereq-use" => {
            let start = line.len() - line.trim_start().len();
            let name = line[start..].get(.."BuildPrereq".len())?;
            let tag = name.eq_ignore_ascii_case("BuildPrereq")
                && line[start + name.len()..].trim_start().starts_with(':');
            let edits = tag.then(|| (start..start + name.len(), "BuildRequires".into()));
            ("Replace BuildPrereq with BuildRequires".into(), edits.into_iter().collect())
        }
        "non-break-space" => {
            let edits = line.match_indices('\u{a0}').map(|(i, s)| (i..i + s.len(), " ".into()));
            ("Replace the non-breaking spaces with spaces".into(), edits.collect())
        }
        _ => return None,
    };
    if edits.is_empty() {
        return None;
    }
    let start = doc.offset(Position::new(diagnostic.range.start.line, 0));
    let edits: Vec<TextEdit> = edits
        .into_iter()
        .map(|(bytes, text): (std::ops::Range<usize>, String)| {
            TextEdit::new(doc.range(start + bytes.start..start + bytes.end), text)
        })
        .collect();
    Some(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), edits)]))),
        is_preferred: Some(true),
        ..Default::default()
    })
}

/// Apply the fixes of all the findings of `current` that don't change what the spec does: those of
/// `fix`, and the removals of the duplicates and of the lines rpm no longer needs.
fn fix_all(doc: &Document, current: &[Diagnostic]) -> Option<CodeAction> {
    let removals =
        current.iter().filter_map(|d| remove_duplicate(doc, d).or_else(|| remove_leftover(doc, d)));
    let mut edits: Vec<TextEdit> = Vec::new();
    for action in removals.chain(current.iter().filter_map(|d| fix(doc, d))) {
        for edit in action.edit?.changes?.into_values().flatten() {
            // Two findings can have the same fix, or one be on a removed line.
            let overlaps = |other: &TextEdit| {
                let (a, b) = (edit.range, other.range);
                a.start == b.start || (a.start < b.end && b.start < a.end)
            };
            if !edits.iter().any(overlaps) {
                edits.push(edit);
            }
        }
    }
    (!edits.is_empty()).then(|| CodeAction {
        title: "Apply all the safe fixes".into(),
        kind: Some(CodeActionKind::SOURCE_FIX_ALL),
        edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), edits)]))),
        ..Default::default()
    })
}

/// Apply shellcheck's own fix of a finding, which `current`, the findings of
/// the text of `doc`, hold: not all the editors send it back.
fn shellcheck_fix(
    doc: &Document,
    diagnostic: &Diagnostic,
    current: &[Diagnostic],
) -> Option<CodeAction> {
    let same = |c: &&Diagnostic| {
        c.source.as_deref() == Some("shellcheck")
            && (&c.range, &c.code, &c.message)
                == (&diagnostic.range, &diagnostic.code, &diagnostic.message)
    };
    let found = current.iter().find(same)?;
    let edits: Vec<TextEdit> = serde_json::from_value(found.data.clone()?).ok()?;
    let Some(NumberOrString::String(code)) = &found.code else { return None };
    Some(CodeAction {
        title: format!("Apply ShellCheck's fix for {code}"),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), edits)]))),
        ..Default::default()
    })
}

/// Remove the definition of a macro that nothing uses, when its first line
/// still defines it.
fn remove_unused(doc: &Document, diagnostic: &Diagnostic) -> Option<CodeAction> {
    let Some(NumberOrString::String(check)) = &diagnostic.code else { return None };
    let name = diagnostic.message.strip_prefix(crate::checks::UNUSED_MACRO)?.trim();
    let name = name.strip_prefix("%{")?.strip_suffix('}')?;
    let mut words = doc.line(diagnostic.range.start.line as usize).split_whitespace();
    let keyword = matches!(words.next(), Some("%global" | "%define"));
    let defined = words.next().is_some_and(|w| w == name || w == format!("{name}()"));
    if check != crate::checks::UNUSED_MACRO || !keyword || !defined {
        return None;
    }
    remove_lines(doc, diagnostic, format!("Remove the unused macro %{name}"))
}

/// Remove a duplicate dependency or file, when its line holds nothing else.
fn remove_duplicate(doc: &Document, diagnostic: &Diagnostic) -> Option<CodeAction> {
    let Some(NumberOrString::String(check)) = &diagnostic.code else { return None };
    let line = doc.line(diagnostic.range.start.line as usize);
    let duplicate = &doc.text[doc.offset(diagnostic.range.start)..doc.offset(diagnostic.range.end)];
    let alone = match check.as_str() {
        crate::duplicates::DEPENDENCY => line.split_once(':')?.1.trim() == duplicate,
        crate::duplicates::FILE => line.trim().trim_matches('"') == duplicate,
        _ => false,
    };
    if !alone || duplicate.is_empty() {
        return None;
    }
    remove_lines(doc, diagnostic, format!("Remove the duplicate {duplicate}"))
}

/// Remove a line that rpm no longer needs.
fn remove_leftover(doc: &Document, diagnostic: &Diagnostic) -> Option<CodeAction> {
    let Some(NumberOrString::String(check)) = &diagnostic.code else { return None };
    let what = match check.as_str() {
        leftovers::BUILDROOT => "BuildRoot",
        leftovers::CLEANING => "cleaning of the buildroot",
        leftovers::DEFATTR => "%defattr",
        _ => return None,
    };
    remove_lines(doc, diagnostic, format!("Remove the unneeded {what}"))
}

/// The quick fix removing the lines of `diagnostic`.
fn remove_lines(doc: &Document, diagnostic: &Diagnostic, title: String) -> Option<CodeAction> {
    let (first, last) = (diagnostic.range.start.line, diagnostic.range.end.line);
    let bytes = doc.offset(Position::new(first, 0))..doc.offset(Position::new(last + 1, 0));
    let edit = TextEdit::new(doc.range(bytes), String::new());
    Some(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), vec![edit])]))),
        is_preferred: Some(true),
        ..Default::default()
    })
}

/// Write the SPDX identifiers of the old names of licenses in `range`: one
/// action for each identifier that a name may mean.
fn replace_licenses(doc: &Document, range: Range) -> impl Iterator<Item = CodeAction> {
    crate::licenses::replacements(doc, range).into_iter().flat_map(move |(name, edits)| {
        let only = edits.len() == 1;
        edits.into_iter().map(move |edit| CodeAction {
            title: format!("Replace {name} with {}", edit.new_text),
            kind: Some(CodeActionKind::QUICKFIX),
            edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), vec![edit])]))),
            is_preferred: Some(only),
            ..Default::default()
        })
    })
}

/// Sort the lines of the tag of dependencies at the start of `range`, like `BuildRequires`, by
/// their dependency. They end at the first line that is not of the same tag, like a comment.
fn sort_dependencies(doc: &Document, range: Range) -> Option<CodeAction> {
    let key = |row: usize| {
        let line = doc.line(row);
        let start = doc.offset(Position::new(row as u32, 0)) + line.len() - line.trim_start().len();
        let node = doc.tree.root_node().descendant_for_byte_range(start, start)?;
        let tag = std::iter::successors(Some(node), tree_sitter::Node::parent)
            .find(|n| n.kind() == "dependency_tag" && n.start_byte() == start)?;
        // A dependency can continue on the next line, in a macro.
        let alone = tag.parent()?.end_byte() <= start + line.trim_start().len() + 1;
        let (name, value) = line.split_once(':')?;
        (alone && !line.ends_with('\\'))
            .then(|| (name.trim().to_lowercase(), value.trim().to_lowercase()))
    };
    let row = range.start.line as usize;
    // The grammar also reads tags in the text of the descriptions.
    if !matches!(crate::warnings::sections(&doc.text).get(row)?.0, "" | "package") {
        return None;
    }
    let (tag, _) = key(row)?;
    let same = |&r: &usize| key(r).is_some_and(|(t, _)| t == tag);
    let first = (0..row).rev().take_while(same).last().unwrap_or(row);
    let last = (row + 1..doc.line_count()).take_while(same).last().unwrap_or(row);
    let mut rows: Vec<usize> = (first..=last).collect();
    rows.sort_by_cached_key(|&r| key(r));
    if rows.is_sorted() {
        return None;
    }
    let bytes = doc.offset(Position::new(first as u32, 0))
        ..doc.offset(Position::new(last as u32, u32::MAX));
    let text = rows.into_iter().map(|r| doc.line(r)).collect::<Vec<_>>().join("\n");
    let name = doc.line(row).split(':').next()?.trim();
    Some(CodeAction {
        title: format!("Sort these {name}"),
        kind: Some(CodeActionKind::REFACTOR_REWRITE),
        edit: Some(WorkspaceEdit::new(HashMap::from([(
            doc.uri.clone(),
            vec![TextEdit::new(doc.range(bytes), text)],
        )]))),
        ..Default::default()
    })
}

/// Where `token`, a macro like `%foo`, starts in `line`, unless a `%`
/// escapes it, like in `%%foo`.
fn unescaped(line: &str, token: &str) -> Vec<usize> {
    line.match_indices(token)
        .map(|(i, _)| i)
        .filter(|&i| line[..i].chars().rev().take_while(|&c| c == '%').count() % 2 == 0)
        .collect()
}

/// The edits writing the `%patchN` of `line` as `%patch -P N`.
fn old_patches(line: &str) -> Vec<(std::ops::Range<usize>, String)> {
    line.match_indices("%patch")
        .filter_map(|(i, _)| {
            let start = i + "%patch".len();
            let digits = line[start..].bytes().take_while(u8::is_ascii_digit).count();
            let end = start + digits;
            let word_end =
                !line[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            (digits > 0 && word_end).then(|| (start..end, format!(" -P {}", &line[start..end])))
        })
        .collect()
}

/// The edits replacing the commands `egrep` and `fgrep` of `line` with
/// `grep -E` and `grep -F`.
fn greps(line: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    [("egrep", "grep -E"), ("fgrep", "grep -F")]
        .into_iter()
        .flat_map(|(old, new)| {
            line.match_indices(old)
                .filter(move |&(i, _)| {
                    !line[..i].ends_with(word) && !line[i + old.len()..].starts_with(word)
                })
                .map(move |(i, _)| (i..i + old.len(), new.to_string()))
        })
        .collect()
}

/// Declare the patch files of the spec's directory it does not name, with
/// the next numbers, after its last patch.
fn declare_patches(doc: &Document) -> Option<CodeAction> {
    let (names, Some(line)) = crate::checks::undeclared_patches(doc) else { return None };
    if names.is_empty() {
        return None;
    }
    let next = crate::completion::next_numbers(doc)[1].1;
    let text: String =
        names.iter().zip(next..).map(|(name, n)| format!("Patch{n}: {name}\n")).collect();
    let at = Position::new(line + 1, 0);
    let title = match names.len() {
        1 => format!("Declare {}", names[0]),
        n => format!("Declare the {n} patch files not declared"),
    };
    Some(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        edit: Some(WorkspaceEdit::new(HashMap::from([(
            doc.uri.clone(),
            vec![TextEdit::new(Range::new(at, at), text)],
        )]))),
        ..Default::default()
    })
}

/// Insert a changelog entry for the spec's EVR at the top of `%changelog`,
/// unless rpmautospec writes the changelog.
fn changelog_entry(doc: &Document, date: &str, packager: &str) -> Option<CodeAction> {
    let edit = entry(doc, date, packager, evr(&links::macro_values(doc)), "")?;
    Some(CodeAction {
        title: "Add a changelog entry".into(),
        kind: Some(CodeActionKind::SOURCE),
        edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), vec![edit])]))),
        ..Default::default()
    })
}

/// The insertion of a changelog entry for `evr` at the top of `%changelog`,
/// with its first item, `item`, unless rpmautospec writes the changelog.
fn entry(
    doc: &Document,
    date: &str,
    packager: &str,
    evr: Option<String>,
    item: &str,
) -> Option<TextEdit> {
    let header = crate::warnings::changelog(doc)?;
    let next = (header + 1..doc.line_count()).map(|i| doc.line(i).trim()).find(|l| !l.is_empty());
    if next == Some("%autochangelog") {
        return None;
    }
    let evr = evr.map(|evr| format!(" - {evr}")).unwrap_or_default();
    let separator = if next.is_some() { "\n" } else { "" };
    let text = format!("* {date} {packager}{evr}\n- {item}\n{separator}");
    let at = Position::new(header as u32 + 1, 0);
    Some(TextEdit::new(Range::new(at, at), text))
}

/// Bump the release, with a changelog entry: the last number of `Release`
/// outside macros, like the 3 of `%{?xsrel}.3%{?dist}`, increments. When the
/// spec's version is not the one of its latest changelog entry, `Release` is
/// 1 instead, followed by the macros it ends with, for the update to that
/// version. There is nothing to bump with `%autorelease`.
fn bump_release(doc: &Document, date: &str, packager: &str) -> Option<CodeAction> {
    let (line, text) = (0..doc.line_count())
        .map(|i| (i, doc.line(i)))
        .find(|(_, l)| l.get(..8).is_some_and(|tag| tag.eq_ignore_ascii_case("release:")))?;
    let release = text[8..].trim();
    if release.contains("%autorelease") {
        return None;
    }
    let mut values = links::macro_values(doc);
    let version = values.get("version").and_then(|v| links::expand(v, &values, 0));
    let (title, new, item) = match (version, latest_version(doc)) {
        (Some(version), Some(latest)) if version != latest => {
            let new = format!("1{}", &release[unsuffixed(release).len()..]);
            (format!("Update to {version}"), new, format!("Update to {version}"))
        }
        _ => {
            let new = bumped(release)?;
            (format!("Bump the release to {new}"), new, String::new())
        }
    };
    let start =
        doc.offset(Position::new(line as u32, 0)) + text.len() - text[8..].trim_start().len();
    let mut edits = vec![TextEdit::new(doc.range(start..start + release.len()), new.clone())];
    values.insert("release".into(), new);
    edits.extend(entry(doc, date, packager, evr(&values), &item));
    Some(CodeAction {
        title,
        kind: Some(CodeActionKind::REFACTOR_REWRITE),
        edit: Some(WorkspaceEdit::new(HashMap::from([(doc.uri.clone(), edits)]))),
        ..Default::default()
    })
}

/// `release` with its last number outside macros incremented, a number
/// between dots, macros or the ends, and not one of a hash, like 219ab5b.
fn bumped(release: &str) -> Option<String> {
    let masked = mask_macros(release);
    let bytes = masked.as_bytes();
    let boundary = |i: Option<&u8>| i.is_none_or(|c| matches!(c, b'.' | b'%'));
    let mut end = masked.len();
    while end > 0 {
        let last = masked[..end].rfind(|c: char| c.is_ascii_digit())?;
        let start = masked[..last].rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + 1);
        if boundary(start.checked_sub(1).map(|i| &bytes[i])) && boundary(bytes.get(last + 1)) {
            let number: u64 = release[start..=last].parse().ok()?;
            return Some(format!("{}{}{}", &release[..start], number + 1, &release[last + 1..]));
        }
        end = start;
    }
    None
}

/// `text` with each of its macros replaced by as many `%`.
fn mask_macros(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('%') {
        masked.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let len = if after.starts_with('{') {
            after.find('}').map_or(after.len(), |j| j + 1)
        } else {
            after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len())
        };
        masked.push_str(&"%".repeat(len + 1));
        rest = &after[len..];
    }
    masked.push_str(rest);
    masked
}

/// `release` without the macros it ends with, like `%{?dist}`.
fn unsuffixed(release: &str) -> &str {
    let masked = mask_macros(release);
    &release[..masked.trim_end_matches('%').len()]
}

/// The version of the latest changelog entry, without its epoch nor release:
/// `1.2` of `* Mon Jan 01 2024 A <a@b> - 1:1.2-3`.
fn latest_version(doc: &Document) -> Option<String> {
    let header = crate::warnings::changelog(doc)?;
    let entry = (header + 1..doc.line_count()).map(|i| doc.line(i)).find(|l| l.starts_with('*'))?;
    let (version, _) = entry.split_whitespace().last()?.rsplit_once('-')?;
    Some(version.rsplit(':').next()?.to_string())
}

/// `[epoch:]version-release`, with the spec's simple macros, `values`,
/// substituted, or `None` when they are not enough, as with `%autorelease`.
fn evr(values: &HashMap<String, String>) -> Option<String> {
    let get = |tag: &str| links::expand(values.get(tag)?, values, 0);
    let epoch = values.get("epoch").map(|_| get("epoch")).unwrap_or(Some(String::new()))?;
    let epoch = if epoch.is_empty() { String::new() } else { format!("{epoch}:") };
    Some(format!("{epoch}{}-{}", get("version")?, get("release")?))
}

/// rpm's `%packager`, else git's user, as `Name <email>`.
fn packager(doc: &Document) -> String {
    let output = |cmd: &mut Command| {
        cmd.output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    if let Some(packager) = output(Command::new("rpm").args(["--eval", "%{?packager}"])) {
        return packager;
    }
    let git = |key| {
        let mut cmd = Command::new("git");
        if let Some(dir) = links::doc_dir(doc) {
            cmd.current_dir(dir);
        }
        output(cmd.args(["config", key]))
    };
    match (git("user.name"), git("user.email")) {
        (Some(name), Some(email)) => format!("{name} <{email}>"),
        (Some(name), None) => name,
        _ => "Packager <email>".into(),
    }
}

/// Today, as a changelog date: `Mon Jan 01 2024`.
fn today() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    changelog_date(secs / 86400)
}

fn changelog_date(days: u64) -> String {
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{} {} {day:02} {year}", WEEKDAYS[(days % 7) as usize], MONTHS[month as usize - 1])
}

/// The command suppressing a finding, of the rpmlintrc and the filter to
/// add to it: specls writes it, rather than the editor, which would leave it
/// in a buffer to save, and lints the specs again.
pub const SUPPRESS: &str = "specls.suppress";

/// Suppress a finding with an `addFilter` in `rpmlintrc`, or else in the
/// rpmlintrc the linter loads beside the spec: `<spec name>.rpmlintrc`, else
/// the first it loads, created when there is none.
fn suppress(
    doc: &Document,
    diagnostic: &Diagnostic,
    rpmlintrc: Option<&Path>,
) -> Option<CodeAction> {
    if !matches!(diagnostic.source.as_deref(), Some("rpmcrab" | "rpmlint")) {
        return None;
    }
    let Some(NumberOrString::String(check)) = &diagnostic.code else { return None };
    let spec = links::doc_path(doc)?;
    let dir = spec.parent()?;
    let own = dir.join(format!("{}.rpmlintrc", spec.file_stem()?.to_string_lossy()));
    let path = match rpmlintrc {
        Some(path) => path.to_path_buf(),
        None if own.is_file() => own,
        None => crate::lint::rpmlintrc_files(dir).into_iter().next().unwrap_or(own),
    };
    let title = format!("Suppress {check} in {}", path.file_name()?.to_string_lossy());
    let filter = format!("addFilter(\"{}\")", regex_escape(check));
    let arguments = vec![path.to_string_lossy().into(), filter.into()];
    Some(CodeAction {
        title: title.clone(),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        command: Some(lsp_types::Command::new(title, SUPPRESS.into(), Some(arguments))),
        ..Default::default()
    })
}

/// Append the line `filter` to the rpmlintrc `path`, created when missing.
pub fn add_filter(path: &Path, filter: &str) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let separator = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(format!("{separator}{filter}\n").as_bytes()))
        .with_context(|| format!("adding {filter} to {}", path.display()))
}

/// `addFilter` takes a regular expression.
fn regex_escape(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let special = "\\.+*?()|[]{}^$".contains(c);
            special.then_some('\\').into_iter().chain([c])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::{doc, parser};

    #[test]
    fn rpm_warnings_of_specls_are_fixed_too() {
        let d = doc("Name: foo\nBuildPrereq: make\n# uses %{name}\n");
        let titles: Vec<String> = crate::warnings::diagnostics(&d, None)
            .iter()
            .filter_map(|w| Some(fix(&d, w)?.title))
            .collect();
        assert_eq!(
            titles,
            ["Replace BuildPrereq with BuildRequires", "Escape %{name} as %%{name}"]
        );
    }

    /// The line `line` of `text` once the fix of the finding `check` on it,
    /// with `details`, is applied, or `None` when there is no fix.
    fn fixed(text: &str, line: u32, check: &str, details: &str) -> Option<String> {
        let d = doc(text);
        let diagnostic = Diagnostic {
            range: Range::new(Position::new(line, 0), Position::new(line, 0)),
            source: Some("rpmcrab".into()),
            code: Some(NumberOrString::String(check.into())),
            message: format!("{check} {details}"),
            ..Default::default()
        };
        let action = fix(&d, &diagnostic)?;
        Some(applied(&d, action).lines().nth(line as usize).unwrap().to_string())
    }

    /// The text of `doc` once `action` is applied.
    fn applied(doc: &Document, action: CodeAction) -> String {
        let mut edits = action.edit.unwrap().changes.unwrap().remove(&doc.uri).unwrap();
        edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
        let mut text = doc.text.clone();
        for e in edits {
            text.replace_range(doc.offset(e.range.start)..doc.offset(e.range.end), &e.new_text);
        }
        text
    }

    #[test]
    fn all_the_safe_fixes_are_applied_at_once() {
        let d = doc("\
BuildRoot: %{foo}
BuildRequires: gcc
BuildRequires: gcc
# %foo and %foo
%prep
%setup
%patch0 -p1
%patch1 -p1
");
        let finding = |line, source: &str, check: &str, details: &str| Diagnostic {
            range: Range::new(Position::new(line, 0), Position::new(line, 0)),
            source: Some(source.into()),
            code: Some(NumberOrString::String(check.into())),
            message: format!("{check} {details}"),
            ..Default::default()
        };
        let mut current = leftovers::diagnostics(&d);
        current.extend(crate::duplicates::diagnostics(&d, &Default::default()));
        current.extend([
            finding(0, "rpmlint", "macro-in-comment", "%{foo}"),
            finding(3, "rpmlint", "macro-in-comment", "%foo"),
            finding(3, "specls", "macro-in-comment", "%foo"),
            finding(5, "rpmlint", "setup-not-quiet", ""),
            finding(6, "rpmlint", "patch-macro-old-format", "%patch0"),
            finding(7, "rpmlint", "patch-macro-old-format", "%patch1"),
        ]);
        let fixed = "\
BuildRequires: gcc
# %%foo and %%foo
%prep
%setup -q
%patch -P 0 -p1
%patch -P 1 -p1
";
        assert_eq!(applied(&d, fix_all(&d, &current).unwrap()), fixed);
        // A choice is left to the packager.
        assert!(fix_all(&d, &[finding(0, "specls", "unused-macro", "%{foo}")]).is_none());
        assert!(fix_all(&d, &[]).is_none());
    }

    #[test]
    fn duplicates_alone_on_their_line_are_removed() {
        let d =
            doc("Name: x\nBuildRequires: gcc\nBuildRequires: gcc\nRequires: a, b\nRequires: b\n\
            %files\n/x/*\n/x/a\n%attr(0755,-,-) /x/b\n");
        let found = crate::checks::diagnostics(&d, Some(&Default::default()));
        let edits: Vec<_> = found
            .iter()
            .filter_map(|f| remove_duplicate(&d, f))
            .map(|a| (a.title, a.edit.unwrap().changes.unwrap().remove(&d.uri).unwrap()[0].range))
            .collect();
        let lines = |a, b| Range::new(Position::new(a, 0), Position::new(b, 0));
        assert_eq!(
            edits,
            [
                ("Remove the duplicate gcc".to_string(), lines(2, 3)),
                ("Remove the duplicate b".to_string(), lines(4, 5)),
                ("Remove the duplicate /x/a".to_string(), lines(7, 8)),
            ]
        );
        // Not with the findings of another version of the text.
        let titles = |current: &[Diagnostic]| {
            let actions = actions(&d, Range::default(), &found, None, false, current).into_iter();
            actions.filter_map(|a| match a {
                CodeActionOrCommand::CodeAction(a) => Some(a.title),
                _ => None,
            })
        };
        assert_eq!(titles(&found).filter(|t| t.starts_with("Remove the")).count(), 3);
        assert_eq!(titles(&found[1..]).filter(|t| t.starts_with("Remove the")).count(), 2);
        assert_eq!(titles(&[]).filter(|t| t.starts_with("Remove the")).count(), 0);
    }

    #[test]
    fn leftovers_are_removed_with_their_line() {
        let d =
            doc("BuildRoot: /x\n%install\nrm -rf %{buildroot}\n%files\n%defattr(-,root,root)\n");
        let edits: Vec<_> = leftovers::diagnostics(&d)
            .iter()
            .filter_map(|f| remove_leftover(&d, f))
            .map(|a| (a.title, a.edit.unwrap().changes.unwrap().remove(&d.uri).unwrap()[0].range))
            .collect();
        let line = |n| Range::new(Position::new(n, 0), Position::new(n + 1, 0));
        assert_eq!(
            edits,
            [
                ("Remove the unneeded BuildRoot".to_string(), line(0)),
                ("Remove the unneeded cleaning of the buildroot".to_string(), line(2)),
                ("Remove the unneeded %defattr".to_string(), line(4)),
            ]
        );
    }

    #[test]
    fn dependencies_are_sorted_up_to_another_line() {
        let text = "\
Name: foo
BuildRequires: a
# With a comment.
BuildRequires:  zlib-devel >= 1.2
buildrequires: pkgconfig(x11)
BuildRequires:  Bison, awk
BuildRequires:\tgcc
Requires: b
Requires: a
%if 1
Requires(post): d
Requires(post): c
%endif
BuildArch: noarch
%description
Requires: b
Requires: a
%package doc
Requires: b
Requires: a
";
        let d = doc(text);
        let sorted = |row| {
            let at = Position::new(row, 3);
            let action = sort_dependencies(&d, Range::new(at, at))?;
            let edits = action.edit.unwrap().changes.unwrap().remove(&d.uri).unwrap();
            let range = edits[0].range;
            Some((action.title, range.start.line, range.end.line, edits[0].new_text.clone()))
        };
        let build = "BuildRequires:  Bison, awk\nBuildRequires:\tgcc\n\
            buildrequires: pkgconfig(x11)\nBuildRequires:  zlib-devel >= 1.2";
        for row in [3, 5, 6] {
            assert_eq!(sorted(row), Some(("Sort these BuildRequires".into(), 3, 6, build.into())));
        }
        let run = Some(("Sort these Requires".into(), 7, 8, "Requires: a\nRequires: b".into()));
        assert_eq!(sorted(7), run);
        assert_eq!(sorted(10).map(|s| (s.1, s.2)), Some((10, 11)));
        assert_eq!(sorted(18).map(|s| (s.1, s.2)), Some((18, 19)));
        for row in [0, 1, 2, 9, 13, 15, 16] {
            assert_eq!(sorted(row), None, "{row}");
        }
    }

    #[test]
    fn unused_macros_are_removed_with_their_lines() {
        let d = doc("%global a 1\n%define b() \\\n  echo\nName: x\n");
        let found = crate::checks::diagnostics(&d, Some(&Default::default()));
        let edits: Vec<_> = found
            .iter()
            .filter_map(|f| remove_unused(&d, f))
            .map(|a| (a.title, a.edit.unwrap().changes.unwrap().remove(&d.uri).unwrap()[0].range))
            .collect();
        let lines = |a, b| Range::new(Position::new(a, 0), Position::new(b, 0));
        assert_eq!(
            edits,
            [
                ("Remove the unused macro %a".to_string(), lines(0, 1)),
                ("Remove the unused macro %b".to_string(), lines(1, 3)),
            ]
        );
        // Not when the line changed since.
        let changed = doc("%global c 1\n");
        assert!(found.iter().all(|f| remove_unused(&changed, f).is_none()));
    }

    #[test]
    fn findings_are_fixed_on_their_lines() {
        let text = "\
Name: foo
BuildPrereq: make
# Built with %foo, not %%foo or %foo_bar
%prep
%setup -n foo
%patch0 -p1
%patch12
%patch -P 3
egrep x | fgrep y; /usr/bin/egrep z; pgrep w; egrep-like
echo a\u{a0}b\u{a0}c
%changelog
* Mon Jan 01 2024 A <a@b> - 1-1
- Use %{name} and %{name}
";
        let fixed = |line, check, details| fixed(text, line, check, details);
        assert_eq!(fixed(1, "buildprereq-use", "make").as_deref(), Some("BuildRequires: make"));
        assert_eq!(
            fixed(2, "macro-in-comment", "%foo").as_deref(),
            Some("# Built with %%foo, not %%foo or %%foo_bar")
        );
        assert_eq!(fixed(4, "setup-not-quiet", "").as_deref(), Some("%setup -q -n foo"));
        assert_eq!(fixed(5, "patch-macro-old-format", "").as_deref(), Some("%patch -P 0 -p1"));
        assert_eq!(fixed(6, "patch-macro-old-format", "").as_deref(), Some("%patch -P 12"));
        assert_eq!(
            fixed(8, "deprecated-grep", "['egrep', 'fgrep']").as_deref(),
            Some("grep -E x | grep -F y; /usr/bin/grep -E z; pgrep w; egrep-like")
        );
        assert_eq!(fixed(9, "non-break-space", "line 10, char 6").as_deref(), Some("echo a b c"));
        assert_eq!(
            fixed(12, "macro-in-%changelog", "%{name}").as_deref(),
            Some("- Use %%{name} and %%{name}")
        );
        // Nothing to fix when the line changed since the finding.
        assert_eq!(fixed(7, "patch-macro-old-format", ""), None);
        assert_eq!(fixed(0, "setup-not-quiet", ""), None);
    }

    #[test]
    fn changelog_dates_follow_the_calendar() {
        assert_eq!(changelog_date(0), "Thu Jan 01 1970");
        assert_eq!(changelog_date(19_723), "Mon Jan 01 2024");
        assert_eq!(changelog_date(20_416), "Mon Nov 24 2025");
        assert_eq!(changelog_date(19_782), "Thu Feb 29 2024");
    }

    #[test]
    fn changelog_entry_carries_the_evr() {
        let d = doc(
            "%global rel 3\nName: foo\nEpoch: 1\nVersion: 2.0\nRelease: %{rel}%{?dist}\n%changelog\n* Old entry\n- x\n",
        );
        let action = changelog_entry(&d, "Mon Jan 01 2024", "A <a@b>").unwrap();
        let edits = &action.edit.unwrap().changes.unwrap()[&d.uri];
        assert_eq!(edits[0].range.start, Position::new(6, 0));
        assert_eq!(edits[0].new_text, "* Mon Jan 01 2024 A <a@b> - 1:2.0-3\n- \n\n");
        // rpmautospec writes the changelog.
        assert!(
            changelog_entry(&doc("Name: foo\n%changelog\n%autochangelog\n"), "d", "p").is_none()
        );
        assert!(changelog_entry(&doc("Name: foo\n%Changelog\n"), "d", "p").is_some());
        // No EVR with %autorelease.
        let d = doc("Name: foo\nVersion: 1\nRelease: %autorelease\n%changelog\n");
        let action = changelog_entry(&d, "D", "P").unwrap();
        assert_eq!(action.edit.unwrap().changes.unwrap()[&d.uri][0].new_text, "* D P\n- \n");
    }

    #[test]
    fn releases_are_bumped() {
        assert_eq!(bumped("1%{?dist}").as_deref(), Some("2%{?dist}"));
        assert_eq!(bumped("%{?xsrel}.3%{?dist}").as_deref(), Some("%{?xsrel}.4%{?dist}"));
        assert_eq!(bumped("6.%{revision}%{?dist}").as_deref(), Some("7.%{revision}%{?dist}"));
        assert_eq!(bumped("1.9.219ab5b%{?dist}").as_deref(), Some("1.10.219ab5b%{?dist}"));
        assert_eq!(bumped("%{?xsrel}%{?dist}"), None);
        assert_eq!(unsuffixed("%{?xsrel}.3%{?dist}"), "%{?xsrel}.3");

        let edits = |text: &str| -> Option<(String, Vec<String>)> {
            let d = doc(text);
            let action = bump_release(&d, "D", "P")?;
            let edits = &action.edit.unwrap().changes.unwrap()[&d.uri];
            Some((action.title, edits.iter().map(|e| e.new_text.clone()).collect()))
        };
        let spec = "Name: foo\nVersion: 2.0\nRelease:  4%{?dist}\n%changelog\n* Old A <a@b> - 2.0-4\n- x\n";
        assert_eq!(
            edits(spec).unwrap(),
            (
                "Bump the release to 5%{?dist}".into(),
                vec!["5%{?dist}".into(), "* D P - 2.0-5\n- \n\n".into()]
            )
        );
        let spec = spec.replace("Version: 2.0", "Version: 2.1");
        assert_eq!(
            edits(&spec).unwrap(),
            (
                "Update to 2.1".into(),
                vec!["1%{?dist}".into(), "* D P - 2.1-1\n- Update to 2.1\n\n".into()]
            )
        );
        assert!(edits("Name: foo\nVersion: 1\nRelease: %autorelease\n").is_none());
    }

    #[test]
    fn suppress_appends_to_or_creates_the_rpmlintrc() {
        let dir = std::env::temp_dir().join(format!("specls-actions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let uri = links::file_uri(&dir.join("foo.spec")).unwrap();
        let d = Document::new(&mut parser(), uri, 1, "Name: foo\n".into()).unwrap();
        let diagnostic = Diagnostic {
            source: Some("rpmlint".into()),
            code: Some(NumberOrString::String("no-%build-section".into())),
            ..Default::default()
        };
        let suppress = |rpmlintrc: Option<&Path>| {
            let action = suppress(&d, &diagnostic, rpmlintrc).unwrap();
            let command = action.command.unwrap();
            let args = command.arguments.unwrap();
            (
                action.title,
                args[0].as_str().unwrap().to_string(),
                args[1].as_str().unwrap().to_string(),
            )
        };
        let (title, path, filter) = suppress(None);
        assert_eq!(title, "Suppress no-%build-section in foo.rpmlintrc");
        assert_eq!(path, dir.join("foo.rpmlintrc").to_string_lossy());
        assert_eq!(filter, "addFilter(\"no-%build-section\")");
        // Created, then appended to, after a last line without its end.
        add_filter(Path::new(&path), &filter).unwrap();
        std::fs::write(&path, "addFilter(\"a\")").unwrap();
        add_filter(Path::new(&path), &filter).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "addFilter(\"a\")\naddFilter(\"no-%build-section\")\n"
        );
        // In the project's rpmlintrc, when given.
        let project = dir.join("lint/foo.rpmlintrc");
        assert_eq!(suppress(Some(&project)).1, project.to_string_lossy());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(regex_escape("a.b+c"), "a\\.b\\+c");
    }
}
