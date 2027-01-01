//! Context-aware completion: tags, section keywords, `%files` directives and
//! macro names, each only where it can be written.

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionItemTag, CompletionList, CompletionTextEdit,
    Documentation, MarkupContent, MarkupKind, Position, Range, TextEdit,
};

use crate::document::Document;
use crate::hover::{self, Manual, manual_key};
use crate::macros;
use crate::packages::Built;
use crate::repos::{Available, Package};

/// The tags whose values name packages: the dependencies, but `Provides`.
const DEPENDENCY_TAGS: &[&str] = &[
    "requires",
    "buildrequires",
    "recommends",
    "suggests",
    "supplements",
    "enhances",
    "orderwithrequires",
    "conflicts",
    "buildconflicts",
    "obsoletes",
];

/// The most packages of the repositories offered at once: the editor asks
/// again as the name is typed.
const PACKAGES: usize = 200;

/// Preamble tags, and whether rpm deprecates them.
const TAGS: &[(&str, bool)] = &[
    ("Name", false),
    ("Version", false),
    ("Release", false),
    ("Epoch", false),
    ("Summary", false),
    ("License", false),
    ("SourceLicense", false),
    ("Group", false),
    ("URL", false),
    ("BugURL", false),
    ("VCS", false),
    ("BuildRequires", false),
    ("BuildConflicts", false),
    ("Requires", false),
    ("Requires(pre)", false),
    ("Requires(post)", false),
    ("Requires(preun)", false),
    ("Requires(postun)", false),
    ("Requires(pretrans)", false),
    ("Requires(posttrans)", false),
    ("Provides", false),
    ("Conflicts", false),
    ("Obsoletes", false),
    ("Recommends", false),
    ("Suggests", false),
    ("Supplements", false),
    ("Enhances", false),
    ("OrderWithRequires", false),
    ("BuildArch", false),
    ("ExclusiveArch", false),
    ("ExcludeArch", false),
    ("ExclusiveOS", false),
    ("ExcludeOS", false),
    ("AutoReq", false),
    ("AutoProv", false),
    ("AutoReqProv", false),
    ("BuildSystem", false),
    ("BuildOption", false),
    ("NoSource", false),
    ("NoPatch", false),
    ("Prefix", false),
    ("Packager", false),
    ("Vendor", false),
    ("Distribution", false),
    ("DistTag", false),
    ("ModularityLabel", false),
    ("BuildRoot", true),
    ("Prereq", true),
    ("BuildPrereq", true),
];

/// Keywords that start a line anywhere.
const KEYWORDS: &[&str] = &[
    "%package",
    "%description",
    "%prep",
    "%generate_buildrequires",
    "%conf",
    "%build",
    "%install",
    "%check",
    "%files",
    "%changelog",
    "%pre",
    "%post",
    "%preun",
    "%postun",
    "%pretrans",
    "%posttrans",
    "%preuntrans",
    "%postuntrans",
    "%verifyscript",
    "%trigger",
    "%triggerin",
    "%triggerun",
    "%triggerpostun",
    "%triggerprein",
    "%filetriggerin",
    "%filetriggerun",
    "%filetriggerpostun",
    "%transfiletriggerin",
    "%transfiletriggerun",
    "%transfiletriggerpostun",
    "%sourcelist",
    "%patchlist",
    "%if",
    "%ifarch",
    "%ifnarch",
    "%ifos",
    "%ifnos",
    "%elif",
    "%elifarch",
    "%elifos",
    "%else",
    "%endif",
    "%define",
    "%global",
    "%undefine",
];

/// Directives starting a `%files` line, and an example of each.
const FILES_DIRECTIVES: &[(&str, &str)] = &[
    ("%license", "%license COPYING"),
    ("%doc", "%doc README.md"),
    ("%docdir", "%docdir %{_datadir}/foo/help"),
    ("%config", "%config %{_sysconfdir}/foo.conf"),
    ("%config(noreplace)", "%config(noreplace) %{_sysconfdir}/foo.conf"),
    ("%config(missingok)", "%config(missingok) %{_sysconfdir}/foo.conf"),
    ("%dir", "%dir %{_sysconfdir}/foo"),
    ("%ghost", "%ghost %{_localstatedir}/log/foo.log"),
    ("%attr(", "%attr(0640, root, adm) %{_sysconfdir}/foo.conf"),
    ("%defattr(", "%defattr(0644, root, root, 0755)"),
    ("%verify(", "%verify(not size mtime filedigest) %{_sysconfdir}/foo.conf"),
    ("%lang(", "%lang(fr) %{_mandir}/fr/man1/foo.1*"),
    ("%exclude", "%exclude %{_libdir}/foo/*.a"),
    ("%artifact", "%artifact %{_datadir}/foo/cache"),
    ("%readme", "%readme %{_docdir}/foo/README.md"),
    ("%missingok", "%missingok %{_sysconfdir}/foo.conf"),
    ("%caps(", "%caps(cap_net_raw=ep) %{_bindir}/foo"),
];

/// rpm's macros listing architectures, like `%{ix86}`.
const ARCH_MACROS: &[&str] = &[
    "alpha",
    "arm",
    "arm32",
    "arm64",
    "ix86",
    "loongarch64",
    "mips",
    "mips32",
    "mips64",
    "mipseb",
    "mipsel",
    "power64",
    "riscv",
    "riscv128",
    "riscv32",
    "riscv64",
    "sparc",
    "x86_64",
];

/// The architectures of rpm's architecture macros, and the others it knows.
const ARCHES: &[&str] = &[
    "aarch64",
    "alpha",
    "alphaev56",
    "alphaev6",
    "alphaev67",
    "amd64",
    "armv3l",
    "armv4b",
    "armv4l",
    "armv4tl",
    "armv5tejl",
    "armv5tel",
    "armv5tl",
    "armv6hl",
    "armv6l",
    "armv7hl",
    "armv7hnl",
    "armv7l",
    "armv8hcnl",
    "armv8hl",
    "armv8hnl",
    "armv8l",
    "athlon",
    "em64t",
    "geode",
    "i386",
    "i486",
    "i586",
    "i686",
    "ia64",
    "loongarch64",
    "m68k",
    "mips",
    "mips64",
    "mips64el",
    "mips64r6",
    "mips64r6el",
    "mipsel",
    "mipsr6",
    "mipsr6el",
    "noarch",
    "pentium3",
    "pentium4",
    "ppc",
    "ppc64",
    "ppc64le",
    "ppc64p7",
    "riscv128",
    "riscv32",
    "riscv64",
    "s390",
    "s390x",
    "sparc",
    "sparc64",
    "sparc64v",
    "sparcv8",
    "sparcv9",
    "sparcv9v",
    "x86_64",
    "x86_64_v2",
    "x86_64_v3",
    "x86_64_v4",
];

/// Where the word being typed starts, and how.
struct Typed {
    /// Where the item's text starts: at the `%` for `%name`, after the brace
    /// and operators for `%{name}`.
    start: usize,
    lead: Lead,
    /// Whether only blanks precede the word on its line.
    line_start: bool,
}

#[derive(PartialEq)]
enum Lead {
    None,
    Percent,
    Brace,
}

fn typed(doc: &Document, position: Position) -> Typed {
    let line = doc.line(position.line as usize);
    let line_offset = doc.offset(Position::new(position.line, 0));
    let cursor = doc.offset(position) - line_offset;
    let before = &line[..cursor];
    let word_start =
        before.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
    let lead_text = &before[..word_start];
    let (lead, start) = if ["%{?", "%{!?", "%{"].iter().any(|l| lead_text.ends_with(l)) {
        (Lead::Brace, word_start)
    } else if lead_text.ends_with('%') && !lead_text.ends_with("%%") {
        (Lead::Percent, word_start - 1)
    } else {
        (Lead::None, word_start)
    };
    let line_start = before[..start.min(word_start)].trim().is_empty() && lead != Lead::Brace;
    Typed { start: line_offset + start, lead, line_start }
}

/// The section the line is in, or `None` in the preamble: the last section
/// header at or before it, found line by line like rpm does, so that the
/// half-typed lines of a buffer being edited cannot hide it.
fn section_at(doc: &Document, line: usize) -> Option<&'static str> {
    (0..=line).rev().find_map(|i| {
        let rest = doc.line(i).strip_prefix('%')?;
        let end =
            rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        Some(match rest[..end].to_ascii_lowercase().as_str() {
            "package" => "package",
            "description" => "description",
            "files" => "files",
            "changelog" => "changelog",
            "sourcelist" | "patchlist" => "filelist",
            "prep"
            | "generate_buildrequires"
            | "conf"
            | "build"
            | "install"
            | "check"
            | "clean"
            | "verifyscript" => "scriptlet",
            k if k.starts_with("pre") || k.starts_with("post") || k.contains("trigger") => {
                "scriptlet"
            }
            _ => return None,
        })
    })
}

pub fn complete(
    doc: &Document,
    position: Position,
    manual: Option<&Manual>,
    system_macros: impl Fn() -> Vec<String>,
) -> Vec<CompletionItem> {
    if doc.line(position.line as usize).trim_start().starts_with('#') {
        return Vec::new();
    }
    if let Some(items) = local_files(doc, position) {
        return items;
    }
    if let Some(items) = arches(doc, position, &system_macros) {
        return items;
    }
    let typed = typed(doc, position);
    let section = section_at(doc, position.line as usize);
    if matches!(section, None | Some("package"))
        && let Some(items) = crate::licenses::complete(doc, position)
    {
        return items;
    }
    let range = doc.range(typed.start..doc.offset(position));
    let item = |label: String, kind, insert: String, deprecated: bool| {
        let docs = hover::describe(manual, &manual_key(label.trim_end_matches(['(', ':', ' '])));
        let documentation = docs.map(|(text, _)| {
            Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value: text })
        });
        CompletionItem {
            filter_text: Some(label.clone()),
            label,
            kind: Some(kind),
            documentation,
            tags: deprecated.then(|| vec![CompletionItemTag::DEPRECATED]),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, insert))),
            ..Default::default()
        }
    };
    let mut items = Vec::new();
    match typed.lead {
        Lead::Percent | Lead::Brace => {
            if section == Some("changelog") {
                return items;
            }
            if typed.lead == Lead::Percent && typed.line_start {
                items.extend(KEYWORDS.iter().map(|k| {
                    item(k.to_string(), CompletionItemKind::KEYWORD, k.to_string(), false)
                }));
                if section == Some("files") {
                    items.extend(FILES_DIRECTIVES.iter().map(|(d, example)| CompletionItem {
                        detail: Some(example.to_string()),
                        ..item(d.to_string(), CompletionItemKind::KEYWORD, d.to_string(), false)
                    }));
                }
            }
            let mut names = local_macros(doc);
            names.extend(system_macros());
            names.sort();
            names.dedup();
            let percent = if typed.lead == Lead::Percent { "%" } else { "" };
            items.extend(names.into_iter().map(|name| {
                let text = format!("{percent}{name}");
                item(text.clone(), CompletionItemKind::VARIABLE, text, false)
            }));
        }
        Lead::None if typed.line_start && matches!(section, None | Some("package")) => {
            for (tag, deprecated) in TAGS {
                items.push(item(
                    format!("{tag}:"),
                    CompletionItemKind::FIELD,
                    format!("{tag}: "),
                    *deprecated,
                ));
            }
            if section.is_none() {
                for (tag, next) in next_numbers(doc) {
                    let label = format!("{tag}{next}:");
                    items.push(item(
                        label.clone(),
                        CompletionItemKind::FIELD,
                        format!("{label} "),
                        false,
                    ));
                }
            }
        }
        Lead::None => {}
    }
    items
}

/// After a `Patch` tag, the patch files beside the spec, or in the SOURCES directory beside its
/// own, that it does not name yet. After a `Source` tag, the other files.
fn local_files(doc: &Document, position: Position) -> Option<Vec<CompletionItem>> {
    let line_offset = doc.offset(Position::new(position.line, 0));
    let before = &doc.line(position.line as usize)[..doc.offset(position) - line_offset];
    let (tag, value) = before.split_once(':')?;
    let tag = tag.trim().trim_end_matches(|c: char| c.is_ascii_digit()).to_lowercase();
    let patch = tag == "patch";
    // A name with macros, or a URL.
    if !patch && tag != "source" || value.contains(['%', '/']) {
        return None;
    }
    let start = line_offset + before.len() - value.trim_start().len();
    let range = doc.range(start..doc.offset(position));
    let dir = crate::links::doc_dir(doc)?;
    let tags = crate::checks::tags(doc);
    let declared: Vec<&str> =
        tags.iter().filter_map(|t| crate::links::basename(t.value.as_deref()?)).collect();
    let mut names: Vec<String> = [dir.join("../SOURCES"), dir]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten().filter(|e| e.path().is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            // The spec, and the lists of the sources kept elsewhere, are no sources.
            let skipped = n.starts_with('.')
                || n.ends_with('~')
                || n.ends_with(".spec")
                || ["sources", "sha1.lst"].contains(&n.as_str());
            patch == (n.ends_with(".patch") || n.ends_with(".diff"))
                && !skipped
                && !declared.contains(&n.as_str())
                // Those of a %patchlist.
                && !(patch && doc.text.contains(n.as_str()))
        })
        .collect();
    names.sort();
    names.dedup();
    Some(
        names
            .into_iter()
            .map(|name| CompletionItem {
                label: name.clone(),
                kind: Some(CompletionItemKind::FILE),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, name))),
                ..Default::default()
            })
            .collect(),
    )
}

/// After `%ifarch`, `%ifnarch` and `%elifarch`, and the `BuildArch`,
/// `ExclusiveArch` and `ExcludeArch` tags, the architectures and rpm's
/// macros listing them, those it defines.
fn arches(
    doc: &Document,
    position: Position,
    system_macros: impl Fn() -> Vec<String>,
) -> Option<Vec<CompletionItem>> {
    let line_offset = doc.offset(Position::new(position.line, 0));
    let before = &doc.line(position.line as usize)[..doc.offset(position) - line_offset];
    let trimmed = before.trim_start();
    let conditional = ["%ifarch", "%ifnarch", "%elifarch"]
        .iter()
        .find_map(|k| trimmed.strip_prefix(k))
        .filter(|rest| rest.starts_with([' ', '\t']));
    let tag = trimmed.split_once(':').filter(|(tag, _)| {
        ["buildarch", "exclusivearch", "excludearch"]
            .contains(&tag.trim_end().to_lowercase().as_str())
    });
    if conditional.is_none() && tag.is_none() {
        return None;
    }
    let mut start = before.rfind([' ', '\t', ',', ':']).map_or(0, |i| i + 1);
    let word = &before[start..];
    // After `%{`, the name alone.
    let brace = word.starts_with("%{");
    if brace {
        start += 2;
    }
    let range = doc.range(line_offset + start..doc.offset(position));
    let item = |label: String, kind, insert: String, filter: String| CompletionItem {
        label,
        kind: Some(kind),
        filter_text: Some(filter),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, insert))),
        ..Default::default()
    };
    let mut items = Vec::new();
    if !word.starts_with('%') {
        let arches = ARCHES.iter().filter(|a| tag.is_some() || **a != "noarch");
        items.extend(arches.map(|a| {
            item(a.to_string(), CompletionItemKind::ENUM_MEMBER, a.to_string(), a.to_string())
        }));
    }
    let defined = system_macros();
    let macros =
        ARCH_MACROS.iter().filter(|m| defined.is_empty() || defined.iter().any(|d| d == *m));
    items.extend(macros.map(|m| {
        let (insert, filter) = match (brace, word.starts_with('%')) {
            (true, _) => (m.to_string(), m.to_string()),
            (false, true) => (format!("%{{{m}}}"), format!("%{m}")),
            (false, false) => (format!("%{{{m}}}"), m.to_string()),
        };
        item(format!("%{{{m}}}"), CompletionItemKind::VARIABLE, insert, filter)
    }));
    Some(items)
}

/// The package name typed in a dependency tag at `position`, with its
/// range: not a macro, nor a version after an operator.
pub fn dependency_typed(doc: &Document, position: Position) -> Option<(Range, String)> {
    if !matches!(section_at(doc, position.line as usize), None | Some("package")) {
        return None;
    }
    let line_offset = doc.offset(Position::new(position.line, 0));
    let before = &doc.line(position.line as usize)[..doc.offset(position) - line_offset];
    let (tag, value) = before.split_once(':')?;
    let tag = tag.trim().split('(').next()?.trim_end().to_lowercase();
    if !DEPENDENCY_TAGS.contains(&tag.as_str()) {
        return None;
    }
    let value_start = before.len() - value.len();
    let mut start = value.rfind([' ', '\t', ',']).map_or(0, |i| i + 1) + value_start;
    // The parentheses opening rich dependencies, like (foo or bar).
    start += before[start..].len() - before[start..].trim_start_matches('(').len();
    let word = &before[start..];
    if word.starts_with('%') || before[..start].trim_end().ends_with(['<', '>', '=']) {
        return None;
    }
    Some((doc.range(line_offset + start..doc.offset(position)), word.to_string()))
}

/// The packages whose names start with `typed`, for its `range`: those the
/// workspace builds, `ours`, first, then those of the repositories.
pub fn packages(
    range: Range,
    typed: &str,
    ours: &[Built],
    available: &Available,
) -> CompletionList {
    let item = |label: &str, detail: String, sort: &str| CompletionItem {
        label: label.to_string(),
        kind: Some(CompletionItemKind::MODULE),
        detail: Some(detail),
        sort_text: Some(format!("{sort}{label}")),
        filter_text: Some(label.to_string()),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, label.to_string()))),
        ..Default::default()
    };
    let detail = |name: &str, Package { name: package, evr, summary }: &Package| {
        if name == package {
            format!("{evr} {summary}").trim().to_string()
        } else {
            format!("{package} {evr}: {summary}")
        }
    };
    let ours = ours.iter().filter(|b| b.name.starts_with(typed));
    let mut items: Vec<CompletionItem> = ours
        .clone()
        .map(|b| {
            let detail = format!("built by the workspace: {}", detail(&b.name, &b.package));
            item(&b.name, detail, "0")
        })
        .collect();
    let mut theirs =
        available.starting_with(typed).filter(|(name, _)| !ours.clone().any(|b| b.name == *name));
    items.extend(
        theirs
            .by_ref()
            .take(PACKAGES)
            .map(|(name, package)| item(name, detail(name, package), "1")),
    );
    CompletionList { is_incomplete: theirs.next().is_some(), items }
}

fn local_macros(doc: &Document) -> Vec<String> {
    macros::occurrences(doc).into_iter().filter(|o| o.definition).map(|o| o.name).collect()
}

/// The next free numbers of the Source and Patch tags.
pub fn next_numbers(doc: &Document) -> [(&'static str, u32); 2] {
    let mut next = [("Source", 0), ("Patch", 0)];
    for line in doc.text.lines() {
        for (tag, n) in next.iter_mut() {
            let Some(rest) = line
                .get(..tag.len())
                .filter(|p| p.eq_ignore_ascii_case(tag))
                .map(|_| &line[tag.len()..])
            else {
                continue;
            };
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if rest[digits.len()..].starts_with(':') {
                *n = (*n).max(digits.parse::<u32>().map_or(1, |d| d + 1));
            }
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;
    use crate::packages::Packages;

    const SPEC: &str = "\
%global srcname foo
Name: %{srcname}
Source0: a.tgz
Source3: b.tgz
Patch0: p.patch
N

%description
Text %sr

%files
%li
/usr/bin/%{src

%changelog
* Mon Jan 01 2024 A <a@b> - 1-1
- %
";

    #[test]
    fn packages_complete_in_dependency_tags() {
        let available = Available::parse(
            "glib2-devel\t2.84\tGLib\tpkgconfig(glib-2.0) = 2.84\nglibc\t2.41\tlibc\t\n",
        );
        let d = doc("\
Name: foo
BuildRequires: gl
Requires: glib2-devel >= 2, (glibc or gl
Requires: %{gl
Provides: gl
BuildRequires:pkg
%description
Requires: gl
");
        let ours = Packages::of(&doc("Name: glib-ours\nVersion: 3\nSummary: Ours\n")).built;
        let list = packages(Range::default(), "glib", &ours, &available);
        let details: Vec<String> = list.items.into_iter().filter_map(|i| i.detail).collect();
        assert_eq!(details, ["built by the workspace: 3 Ours", "2.84 GLib", "2.41 libc"]);
        let labels = |line, character| -> Option<Vec<String>> {
            let (range, typed) = dependency_typed(&d, Position::new(line, character))?;
            assert_eq!(range.end.character - range.start.character, typed.len() as u32);
            let list = packages(range, &typed, &ours, &available);
            Some(list.items.into_iter().map(|i| i.label).collect())
        };
        let all = Some(vec!["glib-ours".to_string(), "glib2-devel".into(), "glibc".into()]);
        assert_eq!(labels(1, 17), all);
        assert_eq!(labels(2, 40), all);
        // A version, a macro, a provide, and a description.
        assert_eq!(labels(2, 26), None);
        assert_eq!(labels(3, 14), None);
        assert_eq!(labels(4, 12), None);
        assert_eq!(labels(5, 17), Some(vec!["pkgconfig(glib-2.0)".to_string()]));
        assert_eq!(labels(7, 12), None);
    }

    fn labels(line: u32, character: u32) -> Vec<String> {
        let d = doc(SPEC);
        complete(&d, Position::new(line, character), None, || vec!["_bindir".into()])
            .into_iter()
            .map(|i| i.label)
            .collect()
    }

    #[test]
    fn tags_complete_at_preamble_line_starts() {
        let found = labels(5, 1);
        assert!(found.contains(&"Name:".to_string()));
        assert!(found.contains(&"Source4:".to_string()));
        assert!(found.contains(&"Patch1:".to_string()));
        assert!(!found.iter().any(|l| l.starts_with('%')));
        // Not in a description's text.
        assert!(labels(8, 2).is_empty());
    }

    #[test]
    fn keywords_and_directives_complete_after_percent() {
        let found = labels(11, 3);
        assert!(found.contains(&"%license".to_string()));
        assert!(found.contains(&"%package".to_string()));
        assert!(found.contains(&"%trigger".to_string()));
        assert!(found.contains(&"%srcname".to_string()));
        assert!(found.contains(&"%_bindir".to_string()));
        // Mid-line, only macros.
        let found = labels(8, 8);
        assert!(found.contains(&"%srcname".to_string()));
        assert!(!found.contains(&"%package".to_string()));
    }

    #[test]
    fn sections_are_found_with_capitals() {
        let d = crate::document::tests::doc("Name: x\n%Files\n/a\n%Build\nmake\n");
        assert_eq!([0, 2, 4].map(|l| section_at(&d, l)), [None, Some("files"), Some("scriptlet")]);
    }

    #[test]
    fn architectures_complete_after_arch_keywords_and_tags() {
        let d = doc("\
BuildArch: no
ExclusiveArch: x86_64, aa
%prep
%ifarch x86
%ifnarch %{ar
%elifarch %ix
%ifarchx
Requires: x8
");
        let items = |line, character| {
            complete(&d, Position::new(line, character), None, || vec!["ix86".into(), "arm".into()])
        };
        let labels = |line, character| -> Vec<String> {
            items(line, character).into_iter().map(|i| i.label).collect()
        };
        let edit = |line, character, label: &str| {
            let items = items(line, character);
            let item = items.iter().find(|i| i.label == label).unwrap();
            let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else { panic!() };
            (edit.range.start.character, edit.new_text.clone())
        };
        // Noarch in the tags only, and rpm's macros it defines.
        assert!(labels(0, 13).contains(&"noarch".to_string()));
        assert!(!labels(3, 11).contains(&"noarch".to_string()));
        assert!(labels(3, 11).contains(&"%{ix86}".to_string()));
        assert!(!labels(3, 11).contains(&"%{riscv}".to_string()));
        assert_eq!(edit(1, 25, "aarch64"), (23, "aarch64".to_string()));
        assert_eq!(edit(3, 11, "x86_64"), (8, "x86_64".to_string()));
        assert_eq!(edit(3, 11, "%{ix86}"), (8, "%{ix86}".to_string()));
        // After %{, the name alone, and after %, the macros only.
        assert_eq!(edit(4, 13, "%{arm}"), (11, "arm".to_string()));
        assert_eq!(labels(5, 13), ["%{arm}", "%{ix86}"]);
        assert_eq!(edit(5, 13, "%{ix86}"), (10, "%{ix86}".to_string()));
        // Not in other keywords and tags.
        assert!(!labels(6, 8).contains(&"x86_64".to_string()));
        assert!(!labels(7, 12).contains(&"x86_64".to_string()));
    }

    #[test]
    fn braced_macros_complete_without_percent() {
        let d = doc(SPEC);
        let items = complete(&d, Position::new(12, 14), None, Vec::new);
        let item = items.iter().find(|i| i.label == "srcname").unwrap();
        let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else { panic!() };
        assert_eq!(edit.range.start, Position::new(12, 11));
        assert_eq!(edit.new_text, "srcname");
        // Nothing in the changelog.
        assert!(labels(16, 3).is_empty());
    }

    #[test]
    fn the_local_files_complete_in_the_source_and_patch_tags() {
        let dir = std::env::temp_dir().join(format!("specls-files-{}", std::process::id()));
        for file in [
            "SPECS/foo.spec",
            "SPECS/foo-1.tgz",
            "SPECS/foo.service",
            "SPECS/sources",
            "SPECS/README",
            "SPECS/a.patch",
            "SOURCES/foo.conf",
            "SOURCES/b.patch",
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let text = "Name: foo\nSource0: https://example.org/%{name}-1.tgz\nSource1: fo\n\
                    Patch0: \nSource2: %{na\nPatch1: a.patch\n%files\n%doc README\n";
        let uri = crate::links::file_uri(&dir.join("SPECS/foo.spec")).unwrap();
        let mut parser = crate::document::tests::parser();
        let d = Document::new(&mut parser, uri, 1, text.into()).unwrap();
        let labels = |line, character| {
            let items = local_files(&d, Position::new(line, character))?;
            Some(items.into_iter().map(|i| i.label).collect::<Vec<_>>())
        };
        assert_eq!(labels(2, 11).unwrap(), ["README", "foo.conf", "foo.service"]);
        assert_eq!(labels(3, 8).unwrap(), ["b.patch"]);
        assert!(labels(1, 20).is_none());
        assert!(labels(4, 13).is_none());
        assert!(labels(0, 7).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
