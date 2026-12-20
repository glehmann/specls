//! The packages of the repositories, to complete the dependencies and to
//! describe them: those of the file given with `--packages`, or else those
//! of dnf's cache.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::SystemTime;

/// The format of the packages, as `dnf repoquery --queryformat` writes them:
/// a line of the name, version and summary of a package, each followed by a
/// tab, then its provides, one per line. The tabs are written as they are:
/// dnf5 does not read `\t`.
const QUERY_FORMAT: &str = "%{name}\t%{evr}\t%{summary}\t%{provides}\n";

/// The namespaces of the provides no spec requires by hand.
const UNOFFERED: &[&str] =
    &["application", "bundled", "config", "debuginfo", "kernel", "metainfo", "mimehandler", "rtld"];

pub struct Package {
    pub name: String,
    pub evr: String,
    pub summary: String,
}

#[derive(Default)]
pub struct Available {
    packages: Vec<Package>,
    /// The package names and the provides worth completing, with their
    /// package, and whether they are its name.
    names: BTreeMap<String, (usize, bool)>,
}

impl Available {
    pub fn parse(text: &str) -> Self {
        let mut available = Self::default();
        for line in text.lines() {
            let provide = match line.split_once('\t') {
                Some((name, rest)) => {
                    let mut fields = rest.splitn(3, '\t');
                    let (evr, summary) = (fields.next().unwrap_or(""), fields.next().unwrap_or(""));
                    available.add(name, true);
                    available.packages.push(Package {
                        name: name.to_string(),
                        evr: evr.to_string(),
                        summary: summary.to_string(),
                    });
                    fields.next().unwrap_or("")
                }
                None => line,
            };
            if let Some(name) = offered(provide) {
                available.add(name, false);
            }
        }
        available
    }

    /// Add `name` for the next package, or the last one for a provide. A
    /// package name wins over the provides of the same name.
    fn add(&mut self, name: &str, package: bool) {
        let Some(index) = self.packages.len().checked_sub(!package as usize) else { return };
        match self.names.entry(name.to_string()) {
            Entry::Vacant(entry) => {
                entry.insert((index, package));
            }
            Entry::Occupied(mut entry) if package && !entry.get().1 => {
                entry.insert((index, package));
            }
            Entry::Occupied(_) => {}
        }
    }

    /// The package names and the provides starting with `prefix`, in order,
    /// with their package.
    pub fn starting_with<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a Package)> {
        self.names
            .range(prefix.to_string()..)
            .take_while(move |(name, _)| name.starts_with(prefix))
            .map(|(name, (index, _))| (name.as_str(), &self.packages[*index]))
    }

    /// What the package or the provide `name` is, in Markdown.
    pub fn describe(&self, name: &str) -> Option<String> {
        let (index, package) = self.names.get(name)?;
        let Package { name: package_name, evr, summary } = &self.packages[*index];
        Some(if *package {
            format!("`{package_name}` {evr}\n\n{summary}")
        } else {
            format!("`{name}`, provided by `{package_name}` {evr}\n\n{summary}")
        })
    }
}

/// The name of a provide worth completing: a capability like
/// `pkgconfig(glib-2.0)`, but not a file, a library, a name for an
/// architecture like `foo(x86-64)`, or one of `UNOFFERED`.
fn offered(provide: &str) -> Option<&str> {
    let name = provide.split(' ').next()?;
    let (namespace, inner) = name.strip_suffix(')')?.split_once('(')?;
    let arch = inner.split_once('-').is_some_and(|(arch, bits)| {
        matches!(bits, "32" | "64") && arch.chars().all(|c| c.is_ascii_alphanumeric())
    });
    let skipped = namespace.is_empty()
        || inner.is_empty()
        || namespace.starts_with('/')
        || namespace.contains(".so")
        || arch
        || UNOFFERED.contains(&namespace);
    (!skipped).then_some(name)
}

/// Where the packages come from: the file of `--packages`, read again when
/// it changes, or else dnf's cache, read once.
pub struct Repos {
    file: Option<PathBuf>,
    modified: Option<SystemTime>,
    available: Option<Available>,
}

impl Repos {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self { file, modified: None, available: None }
    }

    pub fn available(&mut self) -> &Available {
        if let Some(file) = &self.file {
            let modified = std::fs::metadata(file).and_then(|m| m.modified()).ok();
            if modified != self.modified {
                self.modified = modified;
                self.available = None;
            }
        }
        let file = &self.file;
        self.available.get_or_insert_with(|| match file {
            Some(file) => std::fs::read_to_string(file)
                .map(|text| Available::parse(&text))
                .unwrap_or_default(),
            None => dnf(),
        })
    }
}

/// The packages of the repositories in dnf's cache, which is not refreshed:
/// no network access, nor root.
fn dnf() -> Available {
    let output = Command::new("dnf")
        .args(["repoquery", "--cacheonly", "--available", "--latest-limit=1", "--quiet"])
        .args(["--queryformat", QUERY_FORMAT])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            Available::parse(&String::from_utf8_lossy(&output.stdout))
        }
        _ => {
            eprintln!("specls: no packages from dnf's cache: run dnf makecache");
            Available::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGES: &str = "\
glib2-devel\t2.84.1-1.fc42\tA library of handy utility functions\tglib2-devel = 2.84.1-1.fc42
glib2-devel(x86-64) = 2.84.1-1.fc42
pkgconfig(gio-2.0) = 2.84.1
pkgconfig(glib-2.0) = 2.84.1
/usr/bin/glib-genmarshal
glibc\t2.41-5.fc42\tThe GNU libc libraries\tconfig(glibc) = 2.41-5.fc42
libc.so.6()(64bit)
libc.so.6(GLIBC_2.2.5)(64bit)
rtld(GNU_HASH)

pkgconf-pkg-config\t2.3.0-2.fc42\tpkgconf shim\tpkg-config = 0.29.1-3
pkgconfig = 1:0.29.1-3
pkgconfig\t1:0.29.1-3\tA tool for libraries\t
";

    #[test]
    fn the_file_is_read_again_when_it_changes() {
        let file = std::env::temp_dir().join(format!("specls-packages-{}", std::process::id()));
        let mut repos = Repos::new(Some(file.clone()));
        assert!(repos.available().describe("gcc").is_none());
        std::fs::write(&file, "gcc\t15\tcompilers\t\n").unwrap();
        assert!(repos.available().describe("gcc").is_some());
        std::fs::write(&file, "make\t4\tmake\t\n").unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(1);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
        assert!(repos.available().describe("gcc").is_none());
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn packages_and_their_useful_provides_are_offered() {
        let available = Available::parse(PACKAGES);
        let names = |prefix| -> Vec<String> {
            available.starting_with(prefix).map(|(n, p)| format!("{n} {}", p.name)).collect()
        };
        assert_eq!(
            names("g"),
            ["glib2-devel glib2-devel", "glibc glibc"].map(String::from).to_vec()
        );
        assert_eq!(
            names("pkgconf"),
            [
                "pkgconf-pkg-config pkgconf-pkg-config",
                "pkgconfig pkgconfig",
                "pkgconfig(gio-2.0) glib2-devel",
                "pkgconfig(glib-2.0) glib2-devel",
            ]
            .map(String::from)
            .to_vec()
        );
        assert_eq!(names("l"), Vec::<String>::new());
        assert_eq!(
            available.describe("pkgconfig(glib-2.0)").unwrap(),
            "`pkgconfig(glib-2.0)`, provided by `glib2-devel` 2.84.1-1.fc42\n\n\
             A library of handy utility functions"
        );
        assert_eq!(
            available.describe("pkgconfig").unwrap(),
            "`pkgconfig` 1:0.29.1-3\n\nA tool for libraries"
        );
        assert!(available.describe("libc.so.6()(64bit)").is_none());
    }
}
