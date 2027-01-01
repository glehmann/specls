//! Hover: rpm's manual for tags, sections and directives, macro definitions,
//! and the explanation of the diagnostics.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use lsp_types::Range;
use tree_sitter::Node;

use crate::document::Document;
use crate::{container, evr, keywords};

/// Where rpm installs its spec manual. The second one is that of openSUSE.
pub const MANUAL_PATHS: &[&str] = &[
    "/usr/share/doc/rpm/spec.md",
    "/usr/share/doc/packages/rpm/spec.md",
    "/usr/share/doc/rpm/manual/spec.md",
];

/// Where the images of `--container` have the manual they download, as `spec-VERSION.md`.
pub const MANUAL_DIR: &str = "/usr/local/share/specls";

/// The manual of an rpm release is at this address, followed by `VERSION-release/` and
/// `docs/manual/spec.md`.
pub const MANUAL_URL: &str = "https://raw.githubusercontent.com/rpm-software-management/rpm/rpm-";

/// The manual of the older releases, which have none, or that of 4.17, without `%defattr`, `%setup`
/// nor `%package`.
pub const FIRST_MANUAL: &str = "4.18.2";

/// The release whose manual is used without rpm, or when the one of its version is not found. The
/// next releases may only have a redirection to a man page.
pub const LAST_MANUAL: &str = "6.1.0";

/// rpm's spec file manual (`spec.md`), by heading.
pub struct Manual {
    /// Lowercase key → the heading and its text, as Markdown.
    entries: HashMap<String, String>,
    /// The version of rpm it describes, when it is not the one of this system.
    pub version: Option<String>,
}

impl Manual {
    /// The manual at `path`, or the installed one; `None` when there is none:
    /// container images are often installed without documentation.
    pub fn load(path: Option<&Path>) -> Option<Self> {
        let paths: Vec<PathBuf> = match path {
            Some(path) => vec![path.to_path_buf()],
            None => MANUAL_PATHS.iter().map(PathBuf::from).collect(),
        };
        paths.iter().find_map(|path| Self::read(path))
    }

    /// The manual in the file `path`, but not the redirection that later releases may have there.
    fn read(path: &Path) -> Option<Self> {
        let manual = Self::parse(&std::fs::read_to_string(path).ok()?);
        (!manual.entries.is_empty()).then_some(manual)
    }

    /// The manual closest to the version of rpm, from the image of `--container`, from the cache,
    /// or else downloaded with curl to the cache. One of another version in the cache doesn't
    /// prevent the download of a closer one.
    pub fn download() -> Option<Self> {
        let rpm = Command::new("rpm").arg("--version").output().ok().and_then(|output| {
            String::from_utf8_lossy(&output.stdout).split_whitespace().last().map(String::from)
        });
        let cache = container::cache_dir().ok();
        let dirs = [Some(PathBuf::from(MANUAL_DIR)), cache.clone()];
        let (release, manual) = releases(rpm.as_deref()).into_iter().find_map(|release| {
            let name = format!("spec-{release}.md");
            let stored = dirs.iter().flatten().find_map(|dir| Self::read(&dir.join(&name)));
            Some((release, stored.or_else(|| Self::fetch(release, &cache.as_ref()?.join(&name)))?))
        })?;
        let version = (rpm.as_deref() != Some(release)).then(|| release.to_string());
        Some(Self { version, ..manual })
    }

    /// Downloads the manual of `release` to `path`.
    fn fetch(release: &str, path: &Path) -> Option<Self> {
        std::fs::create_dir_all(path.parent()?).ok()?;
        // Another specls may download it too.
        let partial = path.with_extension(format!("{}.partial", std::process::id()));
        let url = format!("{MANUAL_URL}{release}-release/docs/manual/spec.md");
        let mut curl = Command::new("curl");
        curl.args(["-sSfL", "--max-time", "30", "-o"]).arg(&partial).arg(url);
        let downloaded = curl.output().is_ok_and(|output| output.status.success());
        let manual = downloaded.then(|| Self::read(&partial)).flatten();
        // Without a manual, it is what is left of the download.
        let _ = match manual {
            Some(_) => std::fs::rename(partial, path),
            None => std::fs::remove_file(partial),
        };
        manual
    }

    /// Index the text under each heading by the heading's first word (`Name`,
    /// `%prep`, `%license`), its whole text (`basic scriptlets`) and its
    /// `(or X)` alias. Adjacent headings share the text that follows them.
    pub fn parse(text: &str) -> Self {
        let mut entries = HashMap::new();
        let mut headings: Vec<&str> = Vec::new();
        let mut body: Vec<&str> = Vec::new();
        let mut flush = |headings: &mut Vec<&str>, body: &mut Vec<&str>| {
            let text = body.join("\n").trim().to_string();
            if !text.is_empty() {
                let title = headings.iter().map(|h| clean(h)).collect::<Vec<_>>().join(", ");
                for heading in headings.iter() {
                    for key in keys(heading) {
                        entries.entry(key).or_insert_with(|| format!("**{title}**\n\n{text}"));
                    }
                }
            }
            headings.clear();
            body.clear();
        };
        for line in text.lines() {
            if line.starts_with('#') {
                // Only headings with nothing between them share a text.
                if !body.is_empty() {
                    flush(&mut headings, &mut body);
                }
                headings.push(line);
            } else if !headings.is_empty() {
                body.push(line);
            }
        }
        flush(&mut headings, &mut body);
        Self { entries, version: None }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(&key.to_lowercase()).map(String::as_str)
    }
}

/// The releases whose manual suits the version `rpm`, the best one first.
fn releases(rpm: Option<&str>) -> Vec<&str> {
    match rpm {
        Some(rpm) if evr::compare(rpm, FIRST_MANUAL) == Ordering::Less => vec![FIRST_MANUAL],
        Some(rpm) => vec![rpm, LAST_MANUAL],
        None => vec![LAST_MANUAL],
    }
}

/// A heading without its `#` markers, backticks and annotations.
fn clean(heading: &str) -> String {
    let text = heading.trim_matches(|c: char| c == '#' || c.is_whitespace()).replace('`', "");
    let text = match text.find(" (since") {
        Some(i) => &text[..i],
        None => &text,
    };
    text.replace(" (OBSOLETE)", "").trim().to_string()
}

fn keys(heading: &str) -> Vec<String> {
    let text = clean(heading).to_lowercase();
    let first = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == '[')
        .next()
        .unwrap_or_default()
        .to_string();
    let mut keys = vec![first, text.clone()];
    if let Some(start) = text.find("(or ") {
        keys.push(text[start + 4..].trim_end_matches(')').trim().to_string());
    }
    keys
}

/// The help for a keyword: that of specls, or else that of the manual with the version of rpm to
/// tell the user.
pub fn describe(manual: Option<&Manual>, key: &str) -> Option<(String, Option<String>)> {
    keywords::describe(key).map(|text| (text, None)).or_else(|| {
        let manual = manual?;
        Some((manual.get(key)?.to_string(), manual.version.clone()))
    })
}

/// The key of the help for a keyword written in the spec.
pub fn manual_key(word: &str) -> String {
    let word = word.to_lowercase();
    match word.as_str() {
        "%if" | "%ifarch" | "%ifnarch" | "%ifos" | "%ifnos" | "%elif" | "%elifarch" | "%elifos"
        | "%else" | "%endif" => "conditionals".into(),
        _ => word,
    }
}

/// The keyword under the cursor: a preamble tag, a section or conditional
/// keyword, a definition of a macro, or a `%files` directive, with its range.
pub fn keyword_at(doc: &Document, offset: usize) -> Option<(String, Range)> {
    let mut node = doc.tree.root_node().descendant_for_byte_range(offset, offset)?;
    // The parts of Requires(post): are the tokens of a dependency tag.
    if let Some(parent) = node.parent().filter(|p| is_tag(*p)) {
        node = parent;
    }
    let text = doc.node_text(node);
    let word = if is_tag(node) {
        // Source0: → Source, Requires(post): → Requires.
        let end = text.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(text.len());
        text[..end].to_string()
    } else if matches!(
        (node.kind(), text),
        ("builtin", "setup" | "patch" | "autosetup" | "autopatch")
            | ("global" | "define" | "undefine", _)
            | ("simple_macro", "lang")
    ) {
        format!("%{text}")
    } else if text.starts_with('%')
        && (!node.is_named()
            || node.kind().starts_with("section_")
            || matches!(
                node.kind(),
                "file_qualifier" | "config_qualifier" | "attr" | "defattr" | "verify"
            ))
    {
        // %config(noreplace) → %config.
        let end = text[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(text.len(), |i| i + 1);
        text[..end].to_string()
    } else {
        return None;
    };
    Some((manual_key(&word), doc.range(node.byte_range())))
}

fn is_tag(node: Node) -> bool {
    matches!(node.kind(), "tag" | "dependency_tag")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;
    use lsp_types::Position;

    const MANUAL: &str = "\
# Spec file format
### Conditionals

Lines between %if and %endif.

#### Name

The name of the package.

#### Source

Sources.

#### NoSource
#### NoPatch

Marks sources and patches not to include.

#### Recommends (since rpm >= 4.13)
#### Suggests

#### OrderWithRequires

#### BuildArch (or BuildArchitectures)

The architecture.

### %prep

Prepares the sources.

### Basic scriptlets

Runs at install time.

#### `%license` (since rpm >= 4.11)

A license file.
";

    #[test]
    fn manual_indexes_headings_aliases_and_groups() {
        let manual = Manual::parse(MANUAL);
        assert!(manual.get("Name").unwrap().contains("The name of the package."));
        assert!(manual.get("nopatch").unwrap().starts_with("**NoSource, NoPatch**"));
        assert!(manual.get("suggests").is_none());
        assert!(manual.get("orderwithrequires").is_none());
        assert_eq!(manual.get("buildarchitectures"), manual.get("BuildArch"));
        assert!(manual.get("%license").unwrap().starts_with("**%license**"));
        assert!(manual.get("basic scriptlets").is_some());
        assert!(manual.get("conditionals").is_some());
    }

    #[test]
    fn the_manual_is_the_closest_to_the_version_of_rpm() {
        assert_eq!(releases(Some("4.11.3")), ["4.18.2"]);
        assert_eq!(releases(Some("4.17.1")), ["4.18.2"]);
        assert_eq!(releases(Some("4.20.1")), ["4.20.1", "6.1.0"]);
        assert_eq!(releases(None), ["6.1.0"]);
    }

    #[test]
    fn a_redirection_is_no_manual() {
        let path = std::env::temp_dir().join(format!("specls-manual-{}.md", std::process::id()));
        std::fs::write(&path, "---\nredirect_to: ../man/rpm-spec.5\n---\n").unwrap();
        assert!(Manual::load(Some(&path)).is_none());
        std::fs::write(&path, MANUAL).unwrap();
        assert!(Manual::load(Some(&path)).is_some());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn specls_describes_what_the_manual_does_not() {
        let manual = Manual { version: Some("6.1.0".into()), ..Manual::parse(MANUAL) };
        let (text, version) = describe(Some(&manual), "%prep").unwrap();
        assert!(text.contains("Prepares the sources."));
        assert_eq!(version.as_deref(), Some("6.1.0"));
        // Without a manual too.
        let (text, version) = describe(None, "%global").unwrap();
        assert!(text.starts_with("**%global**\n\nDefines a macro"));
        assert!(describe(None, "%trigger").unwrap().0.contains("%trigger -- glibc < 2.40"));
        assert_eq!(version, None);
        assert!(describe(None, "%prep").is_none());
    }

    #[test]
    fn keywords_map_to_manual_headings() {
        let d = doc(
            "Name: foo\nSource0: a.tgz\nRequires(post): x\n%if 1\n%endif\n\n%prep\n%setup -q\n\n%post\nx\n\n%files\n%config(noreplace) /etc/x\n%attr(0644,root,root) /a\n%lang(fr) /b\n\n%global foo 1\n",
        );
        let key = |line, character| {
            keyword_at(&d, d.offset(Position::new(line, character))).map(|(k, _)| k)
        };
        assert_eq!(key(0, 2).as_deref(), Some("name"));
        assert_eq!(key(1, 3).as_deref(), Some("source"));
        assert_eq!(key(2, 3).as_deref(), Some("requires"));
        assert_eq!(key(3, 1).as_deref(), Some("conditionals"));
        assert_eq!(key(6, 2).as_deref(), Some("%prep"));
        assert_eq!(key(7, 2).as_deref(), Some("%setup"));
        assert_eq!(key(9, 2).as_deref(), Some("%post"));
        assert_eq!(key(13, 3).as_deref(), Some("%config"));
        assert_eq!(key(14, 2).as_deref(), Some("%attr"));
        assert_eq!(key(15, 3).as_deref(), Some("%lang"));
        assert_eq!(key(17, 3).as_deref(), Some("%global"));
        // Plain values are no keywords.
        assert_eq!(key(0, 7), None);
    }
}
