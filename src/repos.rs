//! The packages of the repositories, to complete the dependencies, to
//! describe them, to find those no package provides, and the macros they
//! define: those of the file given with `--packages`, or else those of the
//! cache of dnf or yum.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::SystemTime;

use crate::evr;

/// The format of the packages, as `dnf repoquery --queryformat` writes them:
/// a line of the name, version and summary of a package, each followed by a
/// tab, then its provides, one per line. The tabs are written as they are:
/// dnf5 does not read `\t`.
const QUERY_FORMAT: &str = "%{name}\t%{evr}\t%{summary}\t%{provides}\n";

/// The namespaces of the provides no spec requires by hand.
const UNOFFERED: &[&str] = &[
    "application",
    "bundled",
    "config",
    "debuginfo",
    "kernel",
    "metainfo",
    "mimehandler",
    "rpm_macro",
    "rtld",
];

#[derive(Clone)]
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
    /// The versions of the package names and of the provides that specs
    /// require, like `pkg-config`, see `evr`.
    versions: HashMap<String, Vec<String>>,
    /// The macros the packages define, with the first package defining them,
    /// from their `rpm_macro(NAME)` provides, as with Fedora and openSUSE.
    macros: HashMap<String, usize>,
}

impl Available {
    pub fn parse(text: &str) -> Self {
        let mut available = Self::default();
        for line in text.lines() {
            let provide = match line.split_once('\t') {
                Some((name, rest)) => {
                    let mut fields = rest.splitn(3, '\t');
                    let (evr, summary) = (fields.next().unwrap_or(""), fields.next().unwrap_or(""));
                    available.packages.push(Package {
                        name: name.to_string(),
                        // yum writes the epoch 0.
                        evr: evr.strip_prefix("0:").unwrap_or(evr).to_string(),
                        summary: summary.to_string(),
                    });
                    available.add(name, true);
                    available.add_version(name, &format!("= {evr}"));
                    fields.next().unwrap_or("")
                }
                None => line,
            };
            let defined = provide.strip_prefix("rpm_macro(").and_then(|m| m.strip_suffix(')'));
            if let Some(name) = defined.filter(|_| !available.packages.is_empty()) {
                let index = available.packages.len() - 1;
                available.macros.entry(name.to_string()).or_insert(index);
            } else {
                let (name, version) = provide.split_once(' ').unwrap_or((provide, ""));
                if offered(name).is_some() {
                    available.add(name, false);
                    available.add_version(name, version);
                } else if plain(name) {
                    available.add_version(name, version);
                }
            }
        }
        available
    }

    fn add_version(&mut self, name: &str, version: &str) {
        // yum writes the epoch 0.
        let version = version.replacen(" 0:", " ", 1);
        let versions = self.versions.entry(name.to_string()).or_default();
        if !versions.contains(&version) {
            versions.push(version);
        }
    }

    /// Add `name`, the last package or one of its provides. A package name
    /// wins over the provides of the same name, and the latest version of a
    /// package over the others.
    fn add(&mut self, name: &str, package: bool) {
        let Some(index) = self.packages.len().checked_sub(1) else { return };
        match self.names.entry(name.to_string()) {
            Entry::Vacant(entry) => {
                entry.insert((index, package));
            }
            Entry::Occupied(mut entry) => {
                let (current, is_package) = *entry.get();
                let (old, new) = (&self.packages[current], &self.packages[index]);
                let newer = old.name == new.name && evr::compare(&new.evr, &old.evr).is_gt();
                if package && !is_package || package == is_package && newer {
                    entry.insert((index, package));
                }
            }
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

    /// The package names and the provides worth completing.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }

    /// The versions of the packages that are or provide `name`. `None` when
    /// there are no packages, or for the names the repositories don't list,
    /// like files, or that specs don't require by hand, like
    /// `libc.so.6()(64bit)`.
    pub fn versions(&self, name: &str) -> Option<&[String]> {
        if self.packages.is_empty() || !plain(name) && offered(name).is_none() {
            return None;
        }
        Some(self.versions.get(name).map_or(&[], Vec::as_slice))
    }

    /// The package that defines the macro `name`, if any.
    pub fn defining(&self, name: &str) -> Option<&Package> {
        self.macros.get(name).map(|index| &self.packages[*index])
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

/// Whether `name` is a plain name, like `pkg-config`, rather than a file or
/// a capability.
fn plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('/') && !name.contains('(')
}

/// Where the packages come from: the file of `--packages`, read again when
/// it changes, or else the cache of dnf or yum, read once.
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
            None => cache(),
        })
    }
}

/// The packages of the repositories in the cache of dnf, or else of yum, as
/// in CentOS 7, which is not refreshed: no network access, nor root.
fn cache() -> Available {
    let dnf = ["dnf", "repoquery", "--cacheonly", "--available", "--quiet"];
    let yum = ["repoquery", "--cache", "--all", "--show-duplicates"];
    for command in [&dnf[..], &yum[..]] {
        let output = Command::new(command[0])
            .args(&command[1..])
            .args(["--queryformat", QUERY_FORMAT])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if let Ok(output) = output
            && output.status.success()
        {
            return Available::parse(&String::from_utf8_lossy(&output.stdout));
        }
    }
    eprintln!("specls: no packages from the cache of dnf or yum: run dnf makecache");
    Available::default()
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
python3-rpm-macros\t3.13-5.fc42\tRPM macros for Python 3\trpm_macro(py3_build)
rpm_macro(python3_sitelib)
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

    #[test]
    fn the_latest_version_is_described_and_all_are_checked() {
        let available = Available::parse(
            "foo\t1.9-1\told\tfoo-api = 1\nfoo = 0:1.9-1\nfoo\t1.10-1\tnew\tfoo-api = 2\nfoo\t1.8-1\tolder\t\n",
        );
        assert_eq!(available.describe("foo").unwrap(), "`foo` 1.10-1\n\nnew");
        assert_eq!(available.starting_with("foo").count(), 1);
        assert_eq!(available.versions("foo").unwrap(), ["= 1.9-1", "= 1.10-1", "= 1.8-1"]);
        assert_eq!(available.versions("foo-api").unwrap(), ["= 1", "= 2"]);
    }

    #[test]
    fn the_dependencies_are_checked_by_name_and_useful_provides() {
        let available = Available::parse(PACKAGES);
        assert_eq!(available.versions("glibc").unwrap(), ["= 2.41-5.fc42"]);
        assert_eq!(available.versions("pkg-config").unwrap(), ["= 0.29.1-3"]);
        assert_eq!(available.versions("pkgconfig(glib-2.0)").unwrap(), ["= 2.84.1"]);
        assert_eq!(available.versions("pkgconfig(gtk4)"), Some(&[][..]));
        assert_eq!(available.versions("glib3-devel"), Some(&[][..]));
        // Files and libraries are not listed.
        assert_eq!(available.versions("/usr/bin/foo"), None);
        assert_eq!(available.versions("libfoo.so.1()(64bit)"), None);
        assert_eq!(Available::default().versions("glibc"), None);
        assert_eq!(available.defining("py3_build").unwrap().name, "python3-rpm-macros");
        assert_eq!(available.defining("python3_sitelib").unwrap().name, "python3-rpm-macros");
        assert!(available.defining("py3_typo").is_none());
        // The macros are not dependencies to complete.
        assert_eq!(available.versions("rpm_macro(py3_build)"), None);
        assert_eq!(
            Available::parse("bash\t0:4.2\tsh\t\n").describe("bash").unwrap(),
            "`bash` 4.2\n\nsh"
        );
    }
}
