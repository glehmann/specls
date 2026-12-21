//! What the patches hold, for hover: their subject, author and date, and the
//! lines they change in each file, like git's diffstat.

use std::path::Path;

use lsp_types::Position;

use crate::document::Document;
use crate::{checks, links, sysmacros};

/// The options of `%patch` taking an argument, which is no patch number, but
/// for `-P`.
const WITH_ARGUMENT: &[char] = &['b', 'd', 'F', 'p', 'o', 'z', 'P'];

/// The patches named at `position`: the one of a `Patch` tag on its line,
/// those a `%patch` line applies, or the one of `%{PATCHn}`, with the files
/// of those beside the spec or in `../SOURCES`.
pub fn at(doc: &Document, position: Position) -> Vec<(u32, std::path::PathBuf)> {
    let tags = checks::tags(doc);
    let line = doc.line(position.line as usize).trim_start();
    let numbers: Vec<u32> =
        if let Some(tag) = tags.iter().find(|t| t.patch && t.range.start.line == position.line) {
            tag.number.into_iter().collect()
        } else if let Some(rest) = line.strip_prefix("%patch") {
            applied(rest)
        } else {
            let name = sysmacros::name_at(doc, position).unwrap_or_default();
            name.strip_prefix("PATCH").and_then(|n| n.parse().ok()).into_iter().collect()
        };
    let Some(dir) = links::doc_dir(doc) else { return Vec::new() };
    numbers
        .into_iter()
        .filter_map(|n| {
            let tag = tags.iter().find(|t| t.patch && t.number == Some(n))?;
            Some((n, links::local_path(&dir, tag.value.as_deref()?)?))
        })
        .collect()
}

/// The numbers of the patches a `%patch` line applies, from the text after
/// `%patch`: `%patch1`, `%patch -P 1 -P2` or `%patch 1 2`.
fn applied(rest: &str) -> Vec<u32> {
    let mut words = rest.split_whitespace().peekable();
    let mut numbers = Vec::new();
    if let Some(n) = words.peek().and_then(|w| w.parse().ok()).filter(|_| !rest.starts_with(' ')) {
        numbers.push(n);
        words.next();
    }
    while let Some(word) = words.next() {
        let Some(option) = word.strip_prefix('-') else {
            numbers.extend(word.parse::<u32>().ok());
            continue;
        };
        let mut chars = option.chars();
        let Some(letter) = chars.next().filter(|c| WITH_ARGUMENT.contains(c)) else { continue };
        let argument = match chars.as_str() {
            "" => words.next(),
            joined => Some(joined),
        };
        if letter == 'P' {
            numbers.extend(argument.and_then(|a| a.parse::<u32>().ok()));
        }
    }
    numbers
}

/// What the patch file at `path` holds, in Markdown: its subject, author and
/// date, from its git headers or else its first line, and the lines it
/// changes in each file. `None` for a compressed patch.
pub fn describe(number: u32, path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    if [".gz", ".bz2", ".xz", ".zst", ".lzma"].iter().any(|e| name.ends_with(e)) {
        return None;
    }
    let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
    let mut lines = text.lines().peekable();
    let (mut subject, mut author, mut date, mut first) = (None, None, None, None);
    while let Some(line) = lines.next_if(|l| !starts_diff(l)) {
        if let Some(value) = line.strip_prefix("Subject: ") {
            let mut value = value.to_string();
            while let Some(more) = lines.next_if(|l| l.starts_with([' ', '\t'])) {
                value.push(' ');
                value.push_str(more.trim());
            }
            subject = Some(strip_tag(&value).to_string());
        } else if let Some(value) = line.strip_prefix("From: ") {
            author = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("Date: ") {
            date = Some(value.trim().to_string());
        } else if first.is_none() && !line.trim().is_empty() && !line.starts_with("From ") {
            first = Some(line.trim().to_string());
        }
    }
    let mut text = format!("**Patch{number}**: `{name}`");
    if let Some(subject) = subject.or(first) {
        text.push_str(&format!("\n\n{subject}"));
    }
    match (author, date) {
        (Some(author), Some(date)) => text.push_str(&format!("\n\n{author}, {date}")),
        (Some(who), None) | (None, Some(who)) => text.push_str(&format!("\n\n{who}")),
        (None, None) => {}
    }
    let stats = stats(lines);
    if !stats.is_empty() {
        text.push_str(&format!("\n\n```\n{}```", diffstat(&stats)));
    }
    Some(text)
}

fn starts_diff(line: &str) -> bool {
    ["diff ", "--- ", "Index: "].iter().any(|p| line.starts_with(p))
}

/// `subject` without its `[PATCH n/m]` tag.
fn strip_tag(subject: &str) -> &str {
    match subject.strip_prefix('[').and_then(|s| s.split_once("] ")) {
        Some((_, rest)) => rest,
        None => subject,
    }
}

/// The files of a diff, with the lines it adds and removes, from the counts
/// of its hunks, rather than the `+` and `-` of their lines, which may be
/// `+++` lines of the content.
fn stats<'a>(mut lines: impl Iterator<Item = &'a str>) -> Vec<(String, usize, usize)> {
    let mut files: Vec<(String, usize, usize)> = Vec::new();
    let mut old_path = String::new();
    while let Some(line) = lines.next() {
        if let Some(path) = line.strip_prefix("--- ") {
            old_path = path_of(path, "a/");
        } else if let Some(path) = line.strip_prefix("+++ ") {
            let path = path_of(path, "b/");
            files.push((if path == "/dev/null" { old_path.clone() } else { path }, 0, 0));
        } else if let Some(hunk) = line.strip_prefix("@@ -") {
            let count = |range: &str| -> Option<usize> {
                range.split_once(',').map_or(Some(1), |(_, n)| n.parse().ok())
            };
            let mut ranges = hunk.split(' ');
            let old = ranges.next().and_then(count).unwrap_or(0);
            let new = ranges.next().and_then(|r| count(r.strip_prefix('+')?)).unwrap_or(0);
            let (mut old_left, mut new_left) = (old, new);
            let Some(file) = files.last_mut() else { continue };
            while old_left + new_left > 0 {
                let Some(line) = lines.next() else { break };
                match line.chars().next() {
                    Some('-') => (old_left, file.2) = (old_left.saturating_sub(1), file.2 + 1),
                    Some('+') => (new_left, file.1) = (new_left.saturating_sub(1), file.1 + 1),
                    Some('\\') => {}
                    _ => {
                        (old_left, new_left) =
                            (old_left.saturating_sub(1), new_left.saturating_sub(1))
                    }
                }
            }
        }
    }
    files
}

/// The path of a `---` or `+++` line, without git's prefix and the date.
fn path_of(text: &str, prefix: &str) -> String {
    let path = text.split('\t').next().unwrap_or(text).trim_end();
    path.strip_prefix(prefix).unwrap_or(path).to_string()
}

/// The files and their changed lines, like git's diffstat, up to 15 files.
fn diffstat(files: &[(String, usize, usize)]) -> String {
    const SHOWN: usize = 15;
    const WIDTH: usize = 30;
    let width = files.iter().take(SHOWN).map(|f| f.0.chars().count()).max().unwrap_or(0);
    let most = files.iter().map(|f| f.1 + f.2).max().unwrap_or(0).max(1);
    let digits = most.to_string().len();
    let mut text = String::new();
    for (path, added, removed) in files.iter().take(SHOWN) {
        let scale = |n: usize| if most > WIDTH { (n * WIDTH).div_ceil(most) } else { n };
        let bar = format!("{}{}", "+".repeat(scale(*added)), "-".repeat(scale(*removed)));
        text.push_str(&format!(" {path:width$} | {:>digits$} {bar}\n", added + removed));
    }
    if files.len() > SHOWN {
        text.push_str(&format!(" … and {} more files\n", files.len() - SHOWN));
    }
    let (added, removed) = files.iter().fold((0, 0), |(a, r), f| (a + f.1, r + f.2));
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    text.push_str(&format!(
        " {} changed, {}(+), {}(-)\n",
        plural(files.len(), "file"),
        plural(added, "insertion"),
        plural(removed, "deletion")
    ));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;
    use crate::document::tests::parser;

    const PATCH: &str = "\
From 1234 Mon Sep 17 00:00:00 2001
From: Jane Doe <jane@example.com>
Date: Tue, 1 Dec 2026 10:00:00 +0100
Subject: [PATCH 2/3] Fix the build with a
 long subject

The body.
---
 src/a.c | 3 ++-
 1 file changed

diff --git a/src/a.c b/src/a.c
--- a/src/a.c
+++ b/src/a.c
@@ -1,3 +1,4 @@
 one
-two
+++two
+three
 four
diff --git a/old.txt b/old.txt
deleted file mode 100644
--- a/old.txt
+++ /dev/null
@@ -1 +0,0 @@
-gone
";

    #[test]
    fn patches_are_described_from_their_headers_and_hunks() {
        let dir = std::env::temp_dir().join(format!("specls-patches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fix.patch");
        std::fs::write(&path, PATCH).unwrap();
        assert_eq!(
            describe(2, &path).unwrap(),
            "**Patch2**: `fix.patch`\n\nFix the build with a long subject\n\n\
             Jane Doe <jane@example.com>, Tue, 1 Dec 2026 10:00:00 +0100\n\n```\n \
             src/a.c | 3 ++-\n old.txt | 1 -\n \
             2 files changed, 2 insertions(+), 2 deletions(-)\n```"
        );
        std::fs::write(
            &path,
            "Fix it.\n--- foo.c.orig\t2020-01-01\n+++ foo.c\n@@ -1 +1 @@\n-a\n+b\n",
        )
        .unwrap();
        assert!(
            describe(3, &path)
                .unwrap()
                .starts_with("**Patch3**: `fix.patch`\n\nFix it.\n\n```\n foo.c | 2 +-\n")
        );

        let text = "Name: foo\nPatch0: fix.patch\nPatch1: other.patch\n%prep\n%patch -P0 -p1\n%patch 0 -b .orig\npatch < %{PATCH0}\n";
        let uri = links::file_uri(&dir.join("foo.spec")).unwrap();
        let d = Document::new(&mut parser(), uri, 1, text.into()).unwrap();
        let numbers = |line, character| -> Vec<u32> {
            at(&d, Position::new(line, character)).into_iter().map(|(n, _)| n).collect()
        };
        // Patch1 has no file.
        assert_eq!(numbers(1, 3), [0]);
        assert!(numbers(2, 3).is_empty());
        assert_eq!(numbers(4, 1), [0]);
        assert_eq!(numbers(5, 1), [0]);
        assert_eq!(numbers(6, 12), [0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn patch_lines_apply_their_numbers() {
        assert_eq!(applied("1"), [1]);
        assert_eq!(applied(" -P 1 -P2 -p1 -b .orig 3"), [1, 2, 3]);
        assert_eq!(applied(" -p 1 -F 2 -E 4"), [4]);
    }
}
