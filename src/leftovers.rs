//! The lines that rpm needed long ago, and ignores or does itself now: the `BuildRoot` tag, the
//! `rm -rf %{buildroot}` that starts `%install`, and the `%defattr` that sets the defaults.
//! Checked with rpm 4.11, 4.20 and 6.1.

use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag};

use crate::checks::warning;
use crate::document::Document;
use crate::warnings::sections;

pub const BUILDROOT: &str = "unneeded-buildroot";
pub const CLEANING: &str = "unneeded-buildroot-cleaning";
pub const DEFATTR: &str = "unneeded-defattr";

pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    let sections = sections(&doc.text);
    let lines: Vec<&str> = doc.text.split('\n').collect();
    let mut found = Vec::new();
    let mut add = |row: usize, check, details| {
        let start = doc.offset(lsp_types::Position::new(row as u32, 0));
        let range = doc.range(start..start + lines[row].trim_end().len());
        found.push(Diagnostic {
            severity: Some(DiagnosticSeverity::HINT),
            tags: Some(vec![DiagnosticTag::UNNECESSARY]),
            ..warning(range, check, details)
        });
    };
    // The %files section whose attributes are no longer the default ones.
    let mut changed = None;
    for (row, line) in lines.iter().enumerate() {
        let (section, header) = sections[row];
        match section {
            "" if line
                .split_once(':')
                .is_some_and(|(tag, _)| tag.trim().eq_ignore_ascii_case("buildroot")) =>
            {
                add(row, BUILDROOT, "rpm ignores this tag, and sets %{buildroot} itself");
            }
            // The lines of `%install -a` come after others.
            "install" if row == header && line.trim().eq_ignore_ascii_case("%install") => {
                let end = (row + 1..lines.len()).find(|&r| sections[r].1 != header);
                let script = &lines[row + 1..end.unwrap_or(lines.len())];
                let blank = |l: &&str| l.trim().is_empty() || l.trim_start().starts_with('#');
                let first = script.iter().take_while(|l| blank(l)).count();
                if script.get(first).is_some_and(|l| cleans(l))
                    && !script[first + 1..].iter().any(|l| creates(l))
                {
                    add(row + 1 + first, CLEANING, "rpm empties %{buildroot} before %install");
                }
            }
            "files" if line.contains("%defattr") => {
                let compact: String = line.split_whitespace().collect();
                if !["%defattr(-,root,root)", "%defattr(-,root,root,-)"].contains(&compact.as_str())
                {
                    changed = Some(header);
                } else if changed != Some(header) {
                    add(row, DEFATTR, "these are the default attributes");
                }
            }
            _ => {}
        }
    }
    found
}

fn is_buildroot(word: &str) -> bool {
    let word = word.trim_matches(['"', '\'']).trim_end_matches('/').trim_end_matches(['"', '\'']);
    ["%{buildroot}", "%{?buildroot}", "%buildroot", "$RPM_BUILD_ROOT", "${RPM_BUILD_ROOT}"]
        .contains(&word)
}

/// Whether `line` only removes the buildroot, like
/// `[ "%{buildroot}" != "/" ] && rm -rf %{buildroot}`.
fn cleans(line: &str) -> bool {
    let (guard, command) = line.rsplit_once("&&").unwrap_or(("[", line));
    let words: Vec<&str> = command.split_whitespace().collect();
    let [remove, flags @ .., path] = &words[..] else { return false };
    guard.trim_start().starts_with(['[', 't'])
        && ["rm", "/bin/rm", "%{__rm}", "%__rm"].contains(remove)
        && ["-rf", "-fr", "-r -f", "-f -r", "-Rf", "-fR"].contains(&flags.join(" ").as_str())
        && is_buildroot(path)
}

/// Whether `line` creates the buildroot itself, which needs it removed before.
fn creates(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [command, options @ .., path] = &words[..] else { return false };
    let creates = match *command {
        "mkdir" | "%{__mkdir}" => !options.iter().any(|o| o.starts_with('-') && o.contains('p')),
        "cp" | "%{__cp}" | "mv" | "%{__mv}" | "ln" | "%{__ln}" => true,
        _ => false,
    };
    creates && is_buildroot(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    fn found(text: &str) -> Vec<(u32, String)> {
        let code = |d: &Diagnostic| match &d.code {
            Some(lsp_types::NumberOrString::String(code)) => code.clone(),
            _ => unreachable!(),
        };
        diagnostics(&doc(text)).iter().map(|d| (d.range.start.line, code(d))).collect()
    }

    #[test]
    fn the_leftovers_are_found() {
        assert_eq!(
            found(
                "Name: x\nBuildroot: %{_tmppath}/x\n%description\nBuildRoot: text\n\
                 %install\n\n# Clean\nrm -rf $RPM_BUILD_ROOT\nmake install\n\
                 %files\n%defattr(-, root, root, -)\n/a\n"
            ),
            [(1, BUILDROOT.into()), (7, CLEANING.into()), (10, DEFATTR.into())]
        );
    }

    #[test]
    fn the_buildroot_is_only_cleaned_first() {
        let cleaned = |script: &str| !found(&format!("Name: x\n%install\n{script}\n")).is_empty();
        assert!(cleaned("[ \"%{buildroot}\" != \"/\" ] && rm -rf \"%{buildroot}\""));
        assert!(cleaned("%{__rm} -rf %{buildroot}/\nmkdir -p %{buildroot}"));
        assert!(!found("Name: x\n%Install\nrm -rf %{buildroot}\n").is_empty());
        assert!(!cleaned("make install\nrm -rf %{buildroot}"));
        assert!(!cleaned("rm -rf %{buildroot}/usr"));
        assert!(!cleaned("rm -rf %{buildroot} build"));
        assert!(!cleaned("make && rm -rf %{buildroot}"));
        assert!(!cleaned("rm -rf %{buildroot}\nmkdir %{buildroot}"));
        assert!(!cleaned("rm -rf %{buildroot}\ncp -a root %{buildroot}"));
        assert!(found("Name: x\n%install -a\nrm -rf %{buildroot}\n").is_empty());
    }

    #[test]
    fn a_defattr_going_back_to_the_defaults_is_needed() {
        assert_eq!(
            found(
                "%files\n%defattr(644,root,root)\n/a\n%defattr(-,root,root)\n/b\n\
                 %files x\n%defattr(-,root,root)\n%defattr(-,bin,bin)\n"
            ),
            [(6, DEFATTR.into())]
        );
    }
}
