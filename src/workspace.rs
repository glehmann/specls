//! The specs of the workspace, linted as they are on disk for the
//! diagnostics of those not open, and linted again when the files their
//! findings depend on change.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lsp_types::{FileSystemWatcher, GlobPattern};

use crate::{container, lint};

/// How deep the specs are looked for under the roots: `<package>/` for
/// dist-git, `<repository>/<package>/` for the projects of several
/// repositories, without walking a whole home directory.
const DEPTH: usize = 3;

pub struct Workspace {
    roots: Vec<PathBuf>,
    specs: BTreeSet<PathBuf>,
    /// The configuration files of the linter, resolved, as the editor
    /// reports the changes of the files links point to.
    configs: BTreeSet<PathBuf>,
}

impl Workspace {
    /// The specs under `roots`, but in the directories `is_skipped()` tells.
    pub fn scan(roots: &[PathBuf], config: &lint::Config) -> Self {
        let mut specs = BTreeSet::new();
        for root in roots {
            find_specs(root, DEPTH, &mut specs);
        }
        let configs = config
            .config
            .iter()
            .flat_map(|path| match std::fs::read_dir(path) {
                Ok(entries) => entries.filter_map(|e| Some(e.ok()?.path())).collect(),
                Err(_) => vec![path.clone()],
            })
            .filter(|path| path.extension().is_some_and(|e| e == "toml"))
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        Self { roots: roots.to_vec(), specs, configs }
    }

    /// The path of `spec` in the workspace, or its name out of it.
    pub fn relative(&self, spec: &Path) -> String {
        let inside = self.roots.iter().find_map(|root| spec.strip_prefix(root).ok());
        let path = inside.or_else(|| spec.file_name().map(Path::new)).unwrap_or(spec);
        let path = path.to_string_lossy();
        if cfg!(windows) { path.replace('\\', "/") } else { path.into_owned() }
    }

    pub fn specs(&self) -> Vec<PathBuf> {
        self.specs.iter().cloned().collect()
    }

    /// Add the spec of an open document, linted again with the others.
    pub fn add(&mut self, spec: PathBuf) {
        if spec.extension().is_some_and(|e| e == "spec") {
            self.specs.insert(spec);
        }
    }

    /// The files whose changes the editor reports: the specs, the
    /// rpmlintrc files, and the configuration.
    pub fn watchers(&self) -> Vec<FileSystemWatcher> {
        let globs = ["**/*.spec".to_string(), "**/*rpmlintrc".to_string()];
        // With the drive of Windows as the editor writes it, `C:/`.
        let configs = self.configs.iter().map(|p| {
            let path = container::inner(p);
            path.strip_prefix('/')
                .filter(|p| p.get(1..2) == Some(":"))
                .map_or(path.clone(), str::to_string)
        });
        globs
            .into_iter()
            .chain(configs)
            .map(|glob| FileSystemWatcher { glob_pattern: GlobPattern::String(glob), kind: None })
            .collect()
    }

    /// The specs to lint again when `path` changed: itself for a spec, added
    /// to or removed from the workspace, those an rpmlintrc applies to, and
    /// all of them for the configuration.
    pub fn affected(&mut self, path: &Path, deleted: bool, config: &lint::Config) -> Vec<PathBuf> {
        let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        if name.ends_with(".spec") {
            if deleted {
                self.specs.remove(path);
            } else if !self.specs.contains(path) && self.in_skipped_dir(path) {
                return Vec::new();
            } else {
                self.specs.insert(path.to_path_buf());
            }
            return vec![path.to_path_buf()];
        }
        if name.ends_with("rpmlintrc") {
            let package = (path.parent() == config.rpmlintrc_dir.as_deref())
                .then(|| name.strip_suffix(".rpmlintrc"))
                .flatten();
            return self
                .specs
                .iter()
                .filter(|spec| match package {
                    Some(package) => {
                        spec.parent().and_then(Path::file_name)
                            == Some(std::ffi::OsStr::new(package))
                    }
                    None => spec.parent() == path.parent(),
                })
                .cloned()
                .collect();
        }
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if self.configs.iter().any(|c| resolved.starts_with(c)) {
            return self.specs();
        }
        Vec::new()
    }

    fn in_skipped_dir(&self, path: &Path) -> bool {
        self.roots.iter().find_map(|root| path.parent()?.strip_prefix(root).ok()).is_some_and(
            |dir| dir.components().any(|c| is_skipped(&c.as_os_str().to_string_lossy())),
        )
    }
}

/// Whether the specs of the directories named `name` are left out: the hidden
/// ones, and those of the builds of cargo and rpmbuild, where the sources of a
/// package may have specs of their own.
fn is_skipped(name: &str) -> bool {
    name.starts_with('.') || ["target", "BUILD", "BUILDROOT"].contains(&name)
}

fn find_specs(dir: &Path, depth: usize, specs: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 && !is_skipped(&name) {
                find_specs(&path, depth - 1, specs);
            }
        } else if name.ends_with(".spec") && !name.starts_with('.') {
            specs.insert(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_are_found_and_linted_again_with_what_they_depend_on() {
        let dir = std::env::temp_dir().join(format!("specls-workspace-{}", std::process::id()));
        let root = dir.join("project");
        for d in ["base/foo", "base/bar", ".build/work/foo", "BUILD/foo-1.0", "lint", "a/b/c/d"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["base/foo/foo.spec", "base/bar/bar.spec", ".build/work/foo/foo.spec"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        std::fs::write(root.join("a/b/c/d/deep.spec"), "").unwrap();
        let unpacked = root.join("BUILD/foo-1.0/foo.spec");
        std::fs::write(&unpacked, "").unwrap();
        // The configuration through a link, as some build tools give it.
        std::fs::write(root.join("lint/rpmlint.toml"), "").unwrap();
        std::fs::create_dir_all(dir.join("config")).unwrap();
        #[cfg(unix)]
        use std::os::unix::fs::symlink;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_file as symlink;
        symlink(root.join("lint/rpmlint.toml"), dir.join("config/rpmlint.toml")).unwrap();
        let config = lint::Config {
            config: Some(dir.join("config")),
            rpmlintrc_dir: Some(root.join("lint")),
            ..Default::default()
        };
        let mut ws = Workspace::scan(std::slice::from_ref(&root), &config);
        let (foo, bar) = (root.join("base/foo/foo.spec"), root.join("base/bar/bar.spec"));
        // Not in hidden directories, nor in those of the builds, nor too deep.
        assert_eq!(ws.specs(), [bar.clone(), foo.clone()]);
        assert!(ws.watchers().iter().any(|w| matches!(&w.glob_pattern,
            GlobPattern::String(g) if g.ends_with("project/lint/rpmlint.toml"))));
        // The package's rpmlintrc, out of its directory, or one beside it.
        assert_eq!(ws.affected(&root.join("lint/foo.rpmlintrc"), false, &config), [foo]);
        assert_eq!(ws.affected(&root.join("base/bar/bar.rpmlintrc"), false, &config), [bar]);
        assert_eq!(ws.affected(&root.join("lint/rpmlint.toml"), false, &config).len(), 2);
        // A spec, added and removed.
        let baz = root.join("base/baz/baz.spec");
        assert_eq!(ws.affected(&baz, false, &config), std::slice::from_ref(&baz));
        assert_eq!(ws.specs().len(), 3);
        ws.affected(&baz, true, &config);
        assert_eq!(ws.specs().len(), 2);
        assert!(ws.affected(&root.join("README.md"), false, &config).is_empty());
        // A spec that a build unpacks is left out, unless it is open.
        assert!(ws.affected(&unpacked, false, &config).is_empty());
        assert_eq!(ws.specs().len(), 2);
        ws.add(unpacked.clone());
        assert_eq!(ws.affected(&unpacked, false, &config), [unpacked]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
