//! The findings of shellcheck on the shell scripts of a spec: its build
//! sections and its scriptlets. rpm's macros, and the variables rpm sets,
//! like `$RPM_BUILD_ROOT`, become words of their length. The lines of its
//! conditionals and macro definitions, and the branches the build skips,
//! become empty, so the lines and columns of the findings are those of the
//! spec.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};
use lsp_types::{
    CodeDescription, Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range, TextEdit,
};

use crate::document::Document;
use crate::sysmacros::Rpm;

/// The findings that the masked macros make up: a comparison of constants,
/// like `[ "%{?with_x}" = 1 ]`, a loop over one, like `for k in %{kernels}`,
/// and the files sourced, which are not there.
const EXCLUDED: &str = "SC1090,SC1091,SC2043,SC2050,SC2078,SC2157,SC2193,SC2194";

/// The sections of shell scripts, those of the build first.
const BUILD: &[&str] = &[
    "prep_scriptlet",
    "build_scriptlet",
    "install_scriptlet",
    "check_scriptlet",
    "clean_scriptlet",
    "conf_scriptlet",
    "generate_buildrequires",
];
const RUNTIME: &[&str] =
    &["runtime_scriptlet", "runtime_scriptlet_interpreter", "trigger", "file_trigger"];

/// The lines of rpm that a script holds, but that are not shell.
const DIRECTIVES: &[&str] = &[
    "if", "ifarch", "ifnarch", "ifos", "ifnos", "elif", "elifarch", "elifos", "else", "endif",
    "global", "define", "undefine",
];

/// A script of the spec, masked, and the line of the spec of its first line.
struct Script {
    first_line: u32,
    text: String,
}

/// The findings of shellcheck on the scripts of `doc`, with the branches of
/// the conditionals in `inactive` skipped. The macros that neither the spec
/// nor `rpm`, when known, define stay as they are, like rpm leaves them, as
/// in `printf '%s'`.
pub fn check(doc: &Document, inactive: &[Range], rpm: Option<&Rpm>) -> Result<Vec<Diagnostic>> {
    let mut spec: std::collections::HashSet<String> = crate::macros::occurrences(doc)
        .into_iter()
        .filter(|o| o.definition)
        .map(|o| o.name)
        .collect();
    spec.extend(crate::links::TAG_MACROS.iter().map(|t| t.to_string()));
    let defined = |name: &str| {
        rpm.is_none_or(|rpm| rpm.macros.contains_key(name))
            || spec.contains(name)
            || crate::checks::defined_by_rpmbuild(name)
    };
    let scripts = scripts(doc, inactive, &defined);
    if scripts.is_empty() {
        return Ok(Vec::new());
    }
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("specls-shellcheck-{}-{run}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let files: Vec<PathBuf> = (0..scripts.len()).map(|i| dir.join(format!("{i}.sh"))).collect();
    let written: std::io::Result<()> =
        files.iter().zip(&scripts).try_for_each(|(f, s)| std::fs::write(f, &s.text));
    let output = written.and_then(|()| {
        Command::new("shellcheck")
            .args(["--format=json1", "--shell=bash", &format!("--exclude={EXCLUDED}")])
            .args(&files)
            .output()
    });
    std::fs::remove_dir_all(&dir)?;
    let output = output.context("running shellcheck")?;
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).with_context(|| {
        format!("shellcheck: {}", String::from_utf8_lossy(&output.stderr).trim())
    })?;
    let comments = json["comments"].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(comments
        .iter()
        .filter_map(|c| {
            let file = files.iter().position(|f| f.to_str() == c["file"].as_str())?;
            diagnostic(doc, &scripts[file], c)
        })
        .collect())
}

fn diagnostic(doc: &Document, script: &Script, comment: &serde_json::Value) -> Option<Diagnostic> {
    let number = |key: &str| comment[key].as_u64().map(|n| n as u32);
    // shellcheck counts the lines and the characters from 1.
    let position = |line: u32, column: u32| {
        let line = script.first_line + line - 1;
        let text = doc.line(line as usize);
        let byte = text.char_indices().nth(column as usize - 1).map_or(text.len(), |(i, _)| i);
        doc.position(doc.offset(Position::new(line, 0)) + byte)
    };
    let start = position(number("line")?, number("column")?);
    let end = position(number("endLine")?, number("endColumn")?);
    let code = format!("SC{}", number("code")?);
    let severity = match comment["level"].as_str()? {
        "error" => DiagnosticSeverity::ERROR,
        "warning" => DiagnosticSeverity::WARNING,
        "info" => DiagnosticSeverity::INFORMATION,
        _ => DiagnosticSeverity::HINT,
    };
    let href = format!("https://www.shellcheck.net/wiki/{code}").parse().ok()?;
    Some(Diagnostic {
        range: Range::new(start, end),
        severity: Some(severity),
        code_description: Some(CodeDescription { href }),
        message: format!("{code} {}", comment["message"].as_str()?),
        code: Some(NumberOrString::String(code)),
        source: Some("shellcheck".into()),
        data: edits(doc, script, &comment["fix"], &position)
            .and_then(|edits| serde_json::to_value(edits).ok()),
        ..Default::default()
    })
}

/// The edits of a `fix` of shellcheck, with the function giving a position in
/// the spec, unless it replaces a macro, which shellcheck saw masked.
fn edits(
    doc: &Document,
    script: &Script,
    fix: &serde_json::Value,
    position: &dyn Fn(u32, u32) -> Position,
) -> Option<Vec<TextEdit>> {
    let masked: Vec<&str> = script.text.lines().collect();
    let edits: Vec<TextEdit> = fix["replacements"]
        .as_array()?
        .iter()
        .map(|r| {
            let number = |key: &str| r[key].as_u64().map(|n| n as u32);
            let (line, column) = (number("line")?, number("column")?);
            let (end_line, end_column) = (number("endLine")?, number("endColumn")?);
            let range = Range::new(position(line, column), position(end_line, end_column));
            let length = end_column.checked_sub(column).filter(|_| line == end_line)? as usize;
            let seen = masked.get(line as usize - 1)?.chars().skip(column as usize - 1);
            let replaced = &doc.text[doc.offset(range.start)..doc.offset(range.end)];
            let new = r["replacement"].as_str()?;
            // A % would start a macro.
            (seen.take(length).eq(replaced.chars()) && !new.contains('%'))
                .then(|| TextEdit::new(range, new.to_string()))
        })
        .collect::<Option<_>>()?;
    // The order of two edits at the same place would not be sure.
    let alone = |i: usize| edits[..i].iter().all(|e| e.range.start != edits[i].range.start);
    (!edits.is_empty() && (0..edits.len()).all(alone)).then_some(edits)
}

/// The shell scripts of `doc`, masked: the bodies of its sections but those
/// whose interpreter is another, like `-p <lua>`.
fn scripts(doc: &Document, inactive: &[Range], defined: &dyn Fn(&str) -> bool) -> Vec<Script> {
    let mut scripts = Vec::new();
    let mut cursor = doc.tree.walk();
    let mut visit = true;
    loop {
        let node = cursor.node();
        let build = BUILD.contains(&node.kind());
        if visit && (build || RUNTIME.contains(&node.kind())) {
            let program = node
                .child_by_field_name("interpreter")
                .and_then(|i| i.child_by_field_name("program"))
                .map(|p| doc.node_text(p));
            let shell =
                program.is_none_or(|p| matches!(p, "/bin/sh" | "/bin/bash" | "/usr/bin/bash"));
            let mut children = node.walk();
            let body = node.named_children(&mut children).find(|c| c.kind() == "script_block");
            if let Some(body) = body.filter(|_| shell) {
                let first_line = body.start_position().row as u32;
                let mut text = mask(doc.node_text(body), first_line, inactive, defined);
                // rpm runs them with `sh -e`, which stops at a `cd` that fails. The
                // directive takes the line of the section.
                if build {
                    text.insert_str(0, "# shellcheck disable=SC2164\n");
                }
                scripts.push(Script { first_line: first_line - u32::from(build), text });
            }
        } else if visit && cursor.goto_first_child() {
            continue;
        }
        if cursor.goto_next_sibling() {
            visit = true;
        } else if cursor.goto_parent() {
            visit = false;
        } else {
            return scripts;
        }
    }
}

/// `text`, the lines of a script from `first_line`, with the lines that are
/// not shell empty, or a lone `\\` in a command continued on the next line,
/// and the macros of the others replaced by underscores, as many as their
/// characters.
fn mask(text: &str, first_line: u32, inactive: &[Range], defined: &dyn Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut continued = false;
    let mut command_continued = false;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let number = first_line + i as u32;
        let skipped = inactive.iter().any(|r| r.start.line < number && number <= r.end.line)
            || inactive.iter().any(|r| r.start.line == number && r.start.character == 0);
        let word: String = line
            .trim_start()
            .strip_prefix('%')
            .unwrap_or_default()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let directive = line.trim_start().starts_with('%') && DIRECTIVES.contains(&word.as_str());
        if skipped || directive || continued {
            continued = (directive || continued) && line.trim_end().ends_with('\\');
            out.push_str(if command_continued { "\\" } else { "" });
            out.push_str(if line.ends_with('\n') { "\n" } else { "" });
        } else {
            command_continued = line.trim_end().ends_with('\\');
            out.push_str(line);
        }
    }
    masked_macros(&out, defined)
}

/// `text` with its macros, `%name` when `defined`, `%{…}`, `%(…)` and `%[…]`,
/// and the variables of rpm, `$RPM_…` and `${RPM_…}`, replaced by
/// underscores, but its line ends, and `%%` left alone.
fn masked_macros(text: &str, defined: &dyn Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    while let Some(c) = chars.next() {
        if c == '$' {
            let rest = chars.clone();
            let braced = chars.peek() == Some(&'{');
            let word: String = rest.skip(usize::from(braced)).take_while(|&c| name(c)).collect();
            if word.starts_with("RPM_") {
                out.push('_');
                for _ in 0..word.len() + 2 * usize::from(braced) {
                    chars.next();
                    out.push('_');
                }
                continue;
            }
        }
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('%') => {
                out.push_str("%%");
                chars.next();
            }
            Some(&open @ ('{' | '(' | '[')) => {
                let close = match open {
                    '{' => '}',
                    '(' => ')',
                    _ => ']',
                };
                out.push('_');
                let mut depth = 0;
                for c in chars.by_ref() {
                    out.push(if c == '\n' { '\n' } else { '_' });
                    if c == open {
                        depth += 1;
                    } else if c == close {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
            }
            Some(&c) if name(c) || matches!(c, '?' | '!') => {
                let word: String =
                    chars.clone().take_while(|&c| name(c) || matches!(c, '?' | '!')).collect();
                if word.starts_with(['?', '!']) || defined(&word) {
                    out.push('_');
                    for _ in 0..word.len() {
                        chars.next();
                        out.push('_');
                    }
                } else {
                    out.push('%');
                }
            }
            _ => out.push('%'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    #[test]
    fn macros_become_underscores_of_their_length() {
        let all = |_: &str| true;
        let text = "rm -rf %{buildroot}%{_bindir}/x %name\n%{lua:\nprint(1)}\n${a%%%%b} 50%";
        assert_eq!(
            masked_macros(text, &all),
            "rm -rf ______________________/x _____\n______\n_________\n${a%%%%b} 50%"
        );
        let text = "make %{?_smp_mflags} %(nproc)";
        assert_eq!(masked_macros(text, &all), "make _______________ ________");
        let text = "cp $RPM_SOURCE_DIR/a ${RPM_BUILD_ROOT}/b $RPMX";
        assert_eq!(masked_macros(text, &all), "cp _______________/a _________________/b $RPMX");
        // Like rpm, the macros nothing defines stay as they are.
        let name = |n: &str| n == "name";
        assert_eq!(masked_macros("printf '%s' %name %?x", &name), "printf '%s' _____ ___");
    }

    #[test]
    fn scripts_are_the_shell_sections() {
        let d = doc("\
Name: x
%build
%if %{with a}
./configure --a
%else
./configure
%endif
%global f 1
%define g() \\
  echo
%configure \\
%if %{with b}
  --b \\
%endif
  --c
make %{?_smp_mflags}
%post -p <lua>
print(1)
%post -n y -p /bin/sh
echo $1
");
        // The %if branch is inactive.
        let inactive = [Range::new(Position::new(3, 0), Position::new(3, 15))];
        let found: Vec<(u32, String)> =
            scripts(&d, &inactive, &|_| true).into_iter().map(|s| (s.first_line, s.text)).collect();
        let build = "# shellcheck disable=SC2164\n\n\n\n./configure\n\n\n\n\n__________ \\\n\\\n  --b \\\n\\\n  --c\nmake _______________\n";
        assert_eq!(found, [(1, build.to_string()), (19, "echo $1\n".to_string())]);
    }

    #[test]
    fn findings_are_on_the_lines_of_the_spec() {
        let d = doc("Name: x\n%install\n\trm -rf %{buildroot}/$dir\n");
        let Ok(found) = check(&d, &[], None) else { return }; // Without shellcheck.
        let found: Vec<(Range, String)> = found.into_iter().map(|d| (d.range, d.message)).collect();
        let at = Range::new(Position::new(2, 21), Position::new(2, 25));
        assert_eq!(
            found,
            [
                (at, "SC2154 dir is referenced but not assigned.".to_string()),
                (at, "SC2086 Double quote to prevent globbing and word splitting.".to_string()),
            ]
        );
    }

    /// The script of `doc` once all the fixes of shellcheck for `code` are applied.
    fn fixed(text: &str, code: &str) -> String {
        let d = doc(text);
        let found = check(&d, &[], None).unwrap();
        let mut edits: Vec<TextEdit> = found
            .into_iter()
            .filter(|f| f.code == Some(NumberOrString::String(code.into())))
            .filter_map(|f| serde_json::from_value::<Vec<TextEdit>>(f.data?).ok())
            .flatten()
            .collect();
        edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
        let mut text = d.text.clone();
        for e in edits {
            text.replace_range(d.offset(e.range.start)..d.offset(e.range.end), &e.new_text);
        }
        text
    }

    #[test]
    fn fixes_are_those_of_shellcheck_in_the_spec() {
        if Command::new("shellcheck").arg("--version").output().is_err() {
            return;
        }
        let text = "Name: x\n%install\n\trm %{buildroot}/é/$dir%{x} && ls `pwd`\n";
        assert_eq!(
            fixed(text, "SC2086"),
            text.replace("%{buildroot}/é/$dir%{x}", "%{buildroot}/é/\"$dir%{x}\"")
        );
        // Not the one that would replace a macro.
        let text = "Name: x\n%post\nls `echo %{x}`\n";
        let new = fixed(text, "SC2006");
        assert!(new == text || new == text.replace("`echo %{x}`", "$(echo %{x})"), "{new}");
    }
}
