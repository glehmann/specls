//! What rpm expands the macros of a spec to: `rpmspec -P` parses a copy of
//! the buffer, with a `%{echo:}` of the macro before the line using it,
//! which prints its value. rpm then runs the shell and Lua code of the spec,
//! and its macros are those of the system specls runs in: specls does it
//! only in a container of the distribution of the specs.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use lsp_types::Position;

use crate::document::Document;
use crate::{links, macros};

/// How long rpm may take, as the spec's code may not end.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The expansions of the grammar, as written in the spec.
const EXPANSIONS: &[&str] = &[
    "macro_expansion",
    "macro_simple_expansion",
    "macro_parametric_expansion",
    "macro_shell_expansion",
    "macro_expression",
];

/// The macro to expand at `position`, and the line to expand it before: the
/// innermost expansion there, like `%{?_smp_mflags}`, before its line, or
/// the macro a definition defines, after its line. `None` in the changelog,
/// where rpm doesn't expand the macros, and for the expansions on several
/// lines. When the macro there is `parametric`, `%name` takes the rest of its line as arguments.
pub fn target(doc: &Document, position: Position, parametric: bool) -> Option<(String, usize)> {
    if crate::warnings::changelog(doc).is_some_and(|header| header < position.line as usize) {
        return None;
    }
    let offset = doc.offset(position);
    let mut node = doc.tree.root_node().descendant_for_byte_range(offset, offset);
    while let Some(n) = node.filter(|n| !EXPANSIONS.contains(&n.kind())) {
        node = n.parent();
    }
    let (text, line) = match node {
        Some(node) => {
            let row = node.start_position().row;
            let mut text = doc.node_text(node).to_string();
            // In another macro, or before a continuation line, the arguments don't end with the
            // line.
            let nested = std::iter::successors(node.parent(), |n| n.parent())
                .any(|n| EXPANSIONS.contains(&n.kind()));
            if parametric && !text.starts_with("%{") && !nested && !doc.line(row).ends_with('\\') {
                let end = doc.offset(Position::new(row as u32, u32::MAX));
                text = doc.text[node.start_byte()..end].trim_end().to_string();
            }
            (text, logical_start(doc, row))
        }
        None => {
            let defined = macros::occurrences(doc)
                .into_iter()
                .find(|o| o.definition && o.bytes.start <= offset && offset <= o.bytes.end)?;
            let mut end = doc.position(defined.bytes.start).line as usize;
            while doc.line(end).ends_with('\\') && end + 1 < doc.line_count() {
                end += 1;
            }
            (format!("%{{{}}}", defined.name), end + 1)
        }
    };
    (!text.contains('\n')).then_some((text, line))
}

/// The first line of the logical line `line` is in, after the lines ending
/// with `\` it continues.
fn logical_start(doc: &Document, mut line: usize) -> usize {
    while line > 0 && doc.line(line - 1).ends_with('\\') {
        line -= 1;
    }
    line
}

/// What rpm expands `text` to, before the line `line` of `doc`; `None` when
/// rpm doesn't reach the line, like in a branch of a conditional that the
/// build skips.
pub fn value(doc: &Document, text: &str, line: usize) -> Result<Option<String>> {
    let (begin, end) = (marker("begin"), marker("end"));
    let mut lines: Vec<&str> = doc.text.lines().collect();
    // A macro with options takes the rest of its line as arguments, so the end is on the next one.
    let echo = format!("%{{echo:{begin} {text}\n{end}}}");
    lines.insert(line.min(lines.len()), &echo);
    let output = rpmspec(doc, &(lines.join("\n") + "\n"))?;
    let Some((_, rest)) = output.split_once(&begin) else { return Ok(None) };
    let (value, _) = rest.split_once(&end).context("rpm doesn't tell where the value ends")?;
    Ok(Some(value.trim().to_string()))
}

/// The spec as rpm sees it: `rpmspec -P` of the buffer.
pub fn preprocessed(doc: &Document) -> Result<String> {
    rpmspec(doc, &doc.text)
}

fn marker(which: &str) -> String {
    format!("specls-expand-{}-{which}", std::process::id())
}

/// The output of `rpmspec -P` on `text`, as the spec of `doc`: its standard
/// output, then its standard error, where old versions of rpm echo.
fn rpmspec(doc: &Document, text: &str) -> Result<String> {
    let path = links::doc_path(doc).ok_or_else(|| anyhow!("not a file"))?;
    let (dir, copy) = crate::lint::buffer_copy(&path, text, "expand")?;
    let result = run(&dir, &copy, &path);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn run(dir: &Path, copy: &Path, path: &Path) -> Result<String> {
    // The sources of %include %{SOURCE1}, in ../SOURCES or beside the spec.
    let sources = path.parent().map(|d| d.join("../SOURCES")).filter(|d| d.is_dir());
    let sources: PathBuf = sources.unwrap_or_else(|| dir.to_path_buf());
    // Files rather than pipes, which a large output would fill while waiting.
    let (out, err) = (dir.join(".stdout"), dir.join(".stderr"));
    let mut child = Command::new("rpmspec")
        .args(["-P", "--define"])
        .arg(format!("_sourcedir {}", sources.display()))
        .arg(copy)
        .stdin(std::process::Stdio::null())
        .stdout(File::create(&out)?)
        .stderr(File::create(&err)?)
        .spawn()
        .context("running rpmspec")?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("rpmspec took more than {} s", TIMEOUT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let read =
        |p: &Path| String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).into_owned();
    let (stdout, stderr) = (read(&out), read(&err));
    if !status.success() {
        let copy = copy.to_string_lossy();
        let message = stderr.trim().replace(&*copy, &path.to_string_lossy());
        bail!("rpmspec failed: {message}");
    }
    Ok(stdout + &stderr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    #[test]
    fn targets_are_the_innermost_expansions_or_the_macros_defined() {
        let d = doc(
            "Name: foo\n%global mine %{name}-\\\n%{?dist}\nmake %{?_smp_mflags} %{?x:%{y}}\n%changelog\n- %{name}\n",
        );
        let at = |line, character| target(&d, Position::new(line, character), false);
        assert_eq!(at(1, 10), Some(("%{mine}".into(), 3)));
        assert_eq!(at(2, 4), Some(("%{?dist}".into(), 1)));
        assert_eq!(at(3, 10), Some(("%{?_smp_mflags}".into(), 3)));
        assert_eq!(at(3, 28), Some(("%{y}".into(), 3)));
        assert_eq!(at(3, 24), Some(("%{?x:%{y}}".into(), 3)));
        assert_eq!(at(5, 5), None);
        assert_eq!(target(&doc("%Changelog\n- %{name}\n"), Position::new(1, 5), false), None);
    }

    #[test]
    fn a_macro_with_options_has_the_rest_of_its_line_as_arguments() {
        let d = doc(
            "Name: foo\n\n%post\n%systemd_post a.service b.service\n%{systemd_post a.service} x\n%{?x:%systemd_post a.service}\n%systemd_post a \\\n  b\n",
        );
        let at = |line, character, parametric| {
            target(&d, Position::new(line, character), parametric).unwrap().0
        };
        assert_eq!(at(3, 3, true), "%systemd_post a.service b.service");
        assert_eq!(at(3, 3, false), "%systemd_post");
        assert_eq!(at(4, 4, true), "%{systemd_post a.service}");
        assert_eq!(at(5, 8, true), "%systemd_post");
        assert_eq!(at(6, 3, true), "%systemd_post");
    }
}
