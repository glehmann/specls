//! Hover on the licenses of the `License` tags: the name, the category and the approvals of the
//! SPDX identifiers, and the identifiers of the old names, like `GPLv2`.

use lsp_types::{Position, Range};

use crate::document::Document;

/// Written by `xtask/licenses.py`, which tells the format.
const TABLE: &str = include_str!("licenses.tsv");

struct License {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    flags: &'static str,
}

fn rows() -> impl Iterator<Item = Vec<&'static str>> {
    TABLE.lines().filter(|line| !line.starts_with('#')).map(|line| line.split('\t').collect())
}

/// The license or the exception `id`: SPDX compares them without case, and a final `+` also takes
/// the later versions.
fn license(id: &str) -> Option<License> {
    let find = |id: &str| {
        rows().find_map(|row| match row[..] {
            [found, name, category, flags] if found.eq_ignore_ascii_case(id) => {
                Some(License { id: found, name, category, flags })
            }
            _ => None,
        })
    };
    find(id).or_else(|| find(id.strip_suffix('+')?))
}

/// The SPDX expressions that the old name `name` stands for. `LicenseRef-Callaway-` starts the old
/// names that the specs of Fedora converted before their review, with `-` for the spaces.
fn renamed(name: &str) -> Vec<&'static str> {
    let converted = name.strip_prefix("LicenseRef-Callaway-");
    rows()
        .find_map(|row| match row[..] {
            ["=", old, ids]
                if old == name || converted.is_some_and(|c| old.replace(' ', "-") == c) =>
            {
                Some(ids.split('|').collect())
            }
            _ => None,
        })
        .unwrap_or_default()
}

/// The category as shown, and what it means.
fn category(category: &str) -> Option<(&'static str, &'static str)> {
    Some(match category {
        "Permissive" => ("Permissive", "Any work can reuse this code if it keeps the notices."),
        "Copyleft" => (
            "Copyleft",
            "Works based on this code must be distributed under the same license, with their source.",
        ),
        "Copyleft Limited" => (
            "Weak copyleft",
            "Changes to this code stay under this license, but the code that uses it can have \
             another one.",
        ),
        "Public Domain" => ("Public domain", "The authors give up their rights, or have none."),
        "Non-Commercial" => ("Non-commercial", "Commercial use isn't allowed."),
        "Free Restricted" => ("Restricted", "The license restricts how the code can be used."),
        "Source-available" => {
            ("Source-available", "The source is public, but the license restricts its use.")
        }
        "Proprietary Free" => ("Proprietary", "It is free of charge, but not open source."),
        _ => return None,
    })
}

/// What to tell about `license`, but its identifier.
fn details(license: &License) -> String {
    let has = |flag| license.flags.contains(flag);
    // ScanCode finds a few licenses restricted or proprietary that the OSI or the FSF approve.
    let free = ["Permissive", "Copyleft", "Copyleft Limited", "Public Domain"];
    let disputed = (has('o') || has('f')) && !free.contains(&license.category);
    let category = category(license.category).filter(|_| !has('x') && !disputed);
    let facts: Vec<String> = [
        category.map(|(name, _)| format!("**{name}**")),
        has('x').then(|| "Exception to a license".into()),
        has('o').then(|| "OSI approved".into()),
        has('f').then(|| "FSF free".into()),
        has('d').then(|| "deprecated identifier".into()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut parts = vec![license.name.to_string()];
    parts.extend((!facts.is_empty()).then(|| facts.join(" · ")));
    parts.extend(category.map(|(_, meaning)| meaning.to_string()));
    parts.push(format!("[License text](https://spdx.org/licenses/{}.html)", license.id));
    parts.join("\n\n")
}

/// The identifiers that `name` may mean, when it is only close to them: those of all the versions
/// for `LGPL`, or those of version 2 for `GPL2`.
fn similar(name: &str) -> Vec<&'static str> {
    let family_end = name.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(name.len());
    let (family, rest) = name.split_at(family_end);
    // The v of GPLv2.
    let family = family.strip_suffix('v').filter(|_| !rest.is_empty()).unwrap_or(family);
    let version = rest.trim_start_matches(['-', ' ', 'v']);
    let digits = version.find(|c: char| !(c.is_ascii_digit() || c == '.'));
    let (version, suffix) = version.split_at(digits.unwrap_or(version.len()));
    let start = format!("{family}-{version}").to_lowercase();
    let ids = rows().filter_map(|row| match row[..] {
        [id, _, _, flags] if !flags.contains(['d', 'x']) => Some(id),
        _ => None,
    });
    let ids: Vec<_> = ids
        .filter(|id| !family.is_empty() && id.to_lowercase().starts_with(&start))
        .filter(|id| match suffix {
            "+" | "-or-later" => id.ends_with("-or-later"),
            "-only" => id.ends_with("-only"),
            _ => suffix.is_empty(),
        })
        .collect();
    // More would be the ones of a prefix like `CC`, rather than of a license.
    if ids.len() > 10 { Vec::new() } else { ids }
}

/// The help for `name`, an SPDX identifier, an old name, or one close to an identifier.
fn describe(name: &str) -> Option<String> {
    let ids = renamed(name);
    if let Some(license) = license(name) {
        let mut text = format!("**{}**\n\n{}", license.id, details(&license));
        if ids.len() > 1 {
            text += &format!(
                "\n\nIn older specs, `{name}` may also stand for one of {} similar licenses.",
                ids.len() - 1
            );
        }
        return Some(text);
    }
    if let [id] = ids[..] {
        // `GPL-2.0-only WITH Classpath-exception-2.0` has no page of its own.
        let known = license(id).map(|l| format!("\n\n{}", details(&l))).unwrap_or_default();
        return Some(format!("**{name}** is an old name of `{id}`{known}"));
    }
    let (ids, title) = match ids.is_empty() {
        false => (ids, "is an old name of several licenses"),
        true => (similar(name), "isn't an SPDX identifier"),
    };
    let categories: Vec<_> =
        ids.iter().map(|id| license(id).and_then(|l| category(l.category))).collect();
    let common = categories.first()?.filter(|_| categories.iter().all(|c| *c == categories[0]));
    let common = common.map(|(name, meaning)| format!("\n\n**{name}**\n\n{meaning}"));
    let ids: Vec<_> = ids.iter().map(|id| format!("- `{id}`")).collect();
    let common = common.unwrap_or_default();
    Some(format!("**{name}** {title}{common}\n\nIt may mean:\n\n{}", ids.join("\n")))
}

/// The byte ranges of the licenses in the value of a tag. The old names may have spaces and a
/// lower case `with`, like `GPLv2 with exceptions`.
fn names(value: &str) -> Vec<std::ops::Range<usize>> {
    let mut found: Vec<std::ops::Range<usize>> = Vec::new();
    let mut end_of_name = true;
    let mut start = 0;
    for part in value.split_inclusive(|c: char| c.is_whitespace() || "(),/".contains(c)) {
        let word = part.trim_end_matches(|c: char| c.is_whitespace() || "(),/".contains(c));
        if word.eq_ignore_ascii_case("and") || word.eq_ignore_ascii_case("or") || word == "WITH" {
            end_of_name = true;
        } else {
            if !word.is_empty() {
                match found.last_mut().filter(|_| !end_of_name) {
                    Some(last) => last.end = start + word.len(),
                    None => found.push(start..start + word.len()),
                }
                end_of_name = false;
            }
            end_of_name |= part.ends_with(['(', ')', ',', '/']);
        }
        start += part.len();
    }
    found
}

/// The help for the license at `position`, with its range.
pub fn hover(doc: &Document, position: Position) -> Option<(String, Range)> {
    let line = doc.line(position.line as usize);
    let (tag, value) = line.split_once(':')?;
    let tag = tag.trim();
    if !["License", "SourceLicense"].iter().any(|name| tag.eq_ignore_ascii_case(name)) {
        return None;
    }
    let start = doc.offset(Position::new(position.line, 0)) + line.len() - value.len();
    let offset = doc.offset(position).checked_sub(start)?;
    let name = names(value).into_iter().find(|n| n.start <= offset && offset <= n.end)?;
    let text = describe(&value[name.clone()])?;
    Some((text, doc.range(start + name.start..start + name.end)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    #[test]
    fn the_names_are_split_at_the_operators() {
        let split = |value| names(value).into_iter().map(|n| &value[n]).collect::<Vec<_>>();
        assert_eq!(split(" ASL 2.0 and LGPLv2+ and SISSL"), ["ASL 2.0", "LGPLv2+", "SISSL"]);
        assert_eq!(split("(GPLv2 with exceptions) or MIT"), ["GPLv2 with exceptions", "MIT"]);
        assert_eq!(
            split("ISC AND (LGPL-2.1-only WITH OCaml-LGPL-linking-exception OR Zlib)"),
            ["ISC", "LGPL-2.1-only", "OCaml-LGPL-linking-exception", "Zlib"]
        );
    }

    #[test]
    fn a_license_has_its_category_and_an_old_name_its_identifiers() {
        let text = describe("GPL-2.0-only").unwrap();
        assert!(text.starts_with("**GPL-2.0-only**\n\nGNU General Public License v2.0 only"));
        assert!(text.contains("**Copyleft** · OSI approved · FSF free\n"));
        let text = describe("GPLv2").unwrap();
        assert!(text.starts_with("**GPLv2** is an old name of `GPL-2.0-only`\n\nGNU"));
        let text = describe("BSD").unwrap();
        assert!(text.contains("several licenses\n\n**Permissive**"));
        assert!(text.contains("- `BSD-3-Clause`"));
        assert!(describe("MIT").unwrap().contains("In older specs, `MIT` may also"));
        assert!(describe("mpl-2.0").unwrap().contains("**Weak copyleft**"));
        assert!(describe("Apache-2.0+").unwrap().starts_with("**Apache-2.0**"));
        assert!(describe("LicenseRef-Callaway-LGPLv2+").unwrap().contains("`LGPL-2.1-or-later`"));
        let text = describe("LGPL").unwrap();
        assert!(text.starts_with("**LGPL** isn't an SPDX identifier\n\n**Weak copyleft**"));
        assert_eq!(similar("GPL2"), ["GPL-2.0-only", "GPL-2.0-or-later"]);
        assert_eq!(similar("GPL v3+"), ["GPL-3.0-or-later"]);
        assert_eq!(similar("AGPL3-only"), ["AGPL-3.0-only"]);
        assert!(describe("CC").is_none());
        assert!(describe("OpenSSL-linking-exception").is_none());
        assert!(describe("GNU").is_none());
        // Proprietary for ScanCode, but OSI approved.
        assert!(!describe("SISSL").unwrap().contains("Proprietary"));
    }

    #[test]
    fn hover_is_on_the_licenses_of_the_license_tags() {
        let d = doc("Name: MIT\nLicense:  GPLv2 and MIT\n");
        let at = |line, character| hover(&d, Position::new(line, character));
        assert!(at(0, 7).is_none());
        assert!(at(1, 2).is_none());
        assert_eq!(at(1, 12).unwrap().1, Range::new(Position::new(1, 10), Position::new(1, 15)));
        assert!(at(1, 17).is_none());
        assert!(at(1, 21).unwrap().0.starts_with("**MIT**"));
    }
}
