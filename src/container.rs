//! Runs specls in a container of the distribution of the specs, with podman or docker, for its
//! rpm macros, linter and repositories. The container runs an image derived from the given one,
//! with the linter, rpm's manual and the cache of the package manager, built once. specls
//! answers the editor's `initialize` before building it, as editors wait for that answer only so
//! long, then relays the messages to the specls of the container.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use lsp_server::{Message, Notification, Request, Response};
use serde_json::{Value, json};

use crate::hover::{FIRST_MANUAL, LAST_MANUAL, MANUAL_DIR, MANUAL_PATHS, MANUAL_URL};

/// Installs what the image lacks, with the package manager it has, and fills its cache. `$need`
/// lists the packages to install, when the image lacks them: the linter, ShellCheck but with
/// --no-shellcheck, and rpm-build for rpmspec. They are installed one by one, for one missing in the
/// repositories, like rpmlint with XCP-ng 8.3, not to keep the others out: specls then runs
/// without it.
///
/// EL10 has rpmlint only in EPEL, which needs CRB. They are enabled just to install it: the
/// dependencies of the specs are checked against the repositories that the image enables.
///
/// The packages of macros, named `*-rpm-macros` or `*-srpm-macros`, define the macros of the
/// build dependencies, like `%py3_build`. Their own dependencies may be whole toolchains, like
/// golang or R, so they are downloaded, then installed without them: only their macro files
/// matter. One that conflicts with the packages installed is left out.
/// flatpak-rpm-macros is left out too: it is for the builds of Flatpaks, and changes `%dist`. The
/// source packages of the same names, in the repositories that openEuler enables, are not
/// macros, and dnf downloads nothing when it doesn't find one of the packages.
/// zypper stores them in the directories of their repository, whose depth depends on the
/// distribution: openSUSE Leap has one more level than Tumbleweed.
///
/// The images whose distribution has no ShellCheck, or one too old for its json1 format, like
/// XCP-ng 8.3 with 0.3.8 in EPEL 7, get the static binary of a shellcheck release instead. The
/// archive must match its checksum below, which only x86_64 and aarch64 have.
const SHELLCHECK: &str = "\
v=0.12.0; \
case $(uname -m) in \
  x86_64) s=11b3672390576d2dc9d7172d52d51a90f917100b07e0f840a1a96bcc6bc9294e;; \
  aarch64) s=67c620344c90f87fe229844d537bc45499c9e6bb93efeb136d0ccf05b6f51aed;; \
esac; \
shellcheck -f json1 -s sh /dev/null >/dev/null 2>&1 || { test -n \"$s\" \
  && u=https://github.com/koalaman/shellcheck/releases/download/v$v/shellcheck-v$v.linux.$(uname -m).tar.gz \
  && { curl -sSfL --retry 3 -o /tmp/shellcheck.tar.gz $u || wget -q -O /tmp/shellcheck.tar.gz $u; } \
  && echo \"$s  /tmp/shellcheck.tar.gz\" | sha256sum -c - \
  && tar -xzf /tmp/shellcheck.tar.gz -C /usr/local/bin --strip-components=1 shellcheck-v$v/shellcheck; \
  rm -f /tmp/shellcheck.tar.gz; }";

const SETUP: &str = "\
m=/var/tmp/specls-macros; \
macros() { for f in $m/*.rpm $m/*/*/*.rpm $m/*/*/*/*.rpm; do test -e $f && { rpm -i --nodeps --noscripts $f || true; }; done; \
  rm -rf $m; }; \
epel() { ! command -v rpmlint >/dev/null && ! rpm -q epel-release >/dev/null && dnf -y install epel-release \
  && { dnf -y --enablerepo=crb install rpmlint || true; dnf -y remove epel-release; }; }; \
if command -v dnf >/dev/null; then for p in $need; do dnf -y install $p || true; done \
  && { case $need in *rpmlint*) epel || true;; esac; } \
  && { test -e /usr/share/doc/rpm/spec.md || dnf -y --setopt=tsflags= reinstall rpm || true; } \
  && { dnf download --help >/dev/null 2>&1 || dnf -y install 'dnf-command(download)' || true; } \
  && { dnf download --destdir $m \
    $(dnf repoquery -q -x flatpak-rpm-macros --arch noarch,$(uname -m) --latest-limit=1 --qf '%{name} ' \
      '*-rpm-macros' '*-srpm-macros') || true; } \
  && macros && dnf makecache; \
elif command -v yum >/dev/null; then for p in $need; do yum -y install $p || true; done \
  && { yumdownloader --destdir $m $(repoquery -qa --qf '%{name}' '*-rpm-macros' '*-srpm-macros') \
    || true; } \
  && macros && yum makecache; \
elif command -v zypper >/dev/null; then for p in $need; do zypper -n install $p || true; done \
  && { zypper -n --pkg-cache-dir $m download $(zypper -q -n search -t package '*-rpm-macros' \
    | cut -d '|' -f 2 | grep -- '-macros *$') || true; } \
  && macros && zypper -n refresh; \
fi";

/// Downloads the manual of rpm closest to the version of the image, as `Manual::download()` does,
/// when the image has none: with zypper, or an rpm older than its manual.
fn manual() -> String {
    format!(
        "\
grep -qs '^#' {paths} || {{ mkdir -p {MANUAL_DIR}; v=$(rpm --version); v=${{v##* }}; \
  case $v in 4.?|4.?.*|4.1[0-8]*) set {FIRST_MANUAL};; *) set $v {LAST_MANUAL};; esac; \
  for v; do f={MANUAL_DIR}/spec-$v.md; u={MANUAL_URL}$v-release/docs/manual/spec.md; \
    {{ curl -sSfL --retry 3 -o $f $u || wget -q -O $f $u; }} && grep -q '^#' $f && break; rm -f $f; done; true; }}",
        paths = MANUAL_PATHS.join(" "),
    )
}

/// Installs the binary of the release of this version for Linux, when this specls can't run in the
/// container: on macOS and Windows, or when it is not static.
const SPECLS: &str = concat!(
    "\
u=https://github.com/glehmann/specls/releases/download/",
    env!("CARGO_PKG_VERSION"),
    "/specls-",
    env!("CARGO_PKG_VERSION"),
    "-$(uname -m)-unknown-linux-musl.tar.gz; \
for p in tar gzip; do command -v $p >/dev/null || dnf -y install $p || yum -y install $p \
  || zypper -n install $p; done; \
{ curl -sSfL --retry 3 -o /tmp/specls.tar.gz $u || wget -q -O /tmp/specls.tar.gz $u; } \
  && tar -xzf /tmp/specls.tar.gz -C /usr/local/bin specls && rm /tmp/specls.tar.gz"
);

/// Whether this binary runs in a container of any distribution.
const STATIC: bool = cfg!(all(target_os = "linux", target_env = "musl"));

/// The cache directory of specls, in `XDG_CACHE_HOME`, else `~/.cache`, else the one of Windows.
pub fn cache_dir() -> Result<PathBuf> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")))
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from));
    Ok(dir.context("no cache directory: give --macro-cache")?.join("specls"))
}

/// Whether specls runs in a container, of podman or docker: its macros, its linter and its
/// repositories are then those of the distribution of the specs.
pub fn inside() -> bool {
    ["/run/.containerenv", "/.dockerenv"].iter().any(|p| Path::new(p).exists())
}

/// The path in the container of `path`, on the host: the same one, but on Windows, where
/// `C:\\specs` is `/C:/specs`. The URI that the editor gives it, `file:///C:/specs`, then names it
/// in the container too.
pub fn inner(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) { from_windows(&path) } else { path.into_owned() }
}

fn from_windows(path: &str) -> String {
    // What canonicalize() adds.
    let path = path.strip_prefix(r"\\?\").unwrap_or(path).replace('\\', "/");
    if path.get(1..2) == Some(":") { format!("/{path}") } else { path }
}

/// The options mounting `dir` in the container. The editors of Windows write the letter of the
/// drive in lower or upper case, so it is mounted at both.
fn mount(dir: &Path) -> Vec<String> {
    let (source, target) = (dir.to_string_lossy(), inner(dir));
    let source = source.strip_prefix(r"\\?\").unwrap_or(&source);
    let mut targets = vec![target.clone()];
    if cfg!(windows) && target.get(2..3) == Some(":") {
        let (drive, rest) = target.split_at(2);
        targets = vec![drive.to_lowercase() + rest, drive.to_uppercase() + rest];
    }
    // Not with -v, which splits the paths at `:`.
    let option = |target| format!("--mount=type=bind,\"source={source}\",\"target={target}\"");
    targets.into_iter().map(option).collect()
}

/// Runs specls in a container of `image`, with `args`, for the editor: the paths of `mounts` and
/// the current directory, the root of the workspace, are shared at the path that [`inner`] gives.
pub fn serve(
    image: &str,
    mut args: Vec<String>,
    mut mounts: Vec<PathBuf>,
    rpmlint: bool,
    shellcheck: bool,
) -> Result<()> {
    let engine = engine()?;
    if std::io::stdin().is_terminal() {
        eprintln!(
            "specls: {} is ready",
            derived_image(engine, image, rpmlint, shellcheck, || Ok(()))?
        );
        return Ok(());
    }
    // The specls of the container has the same version, with the same capabilities.
    let mut input = BufReader::new(std::io::stdin());
    let Some(Message::Request(initialize)) = Message::read(&mut input)? else {
        bail!("the editor did not start with initialize");
    };
    let capabilities = json!({ "capabilities": crate::capabilities() });
    Message::Response(Response::new_ok(initialize.id.clone(), capabilities))
        .write(&mut std::io::stdout())?;
    // The editor takes requests only once it has sent `initialized`, for the container's specls.
    let initialized = Message::read(&mut input)?.context("the editor left after initialize")?;
    let supported = initialize.params.pointer("/capabilities/window/workDoneProgress")
        == Some(&Value::Bool(true));
    let mut shown = false;
    let tag = derived_image(engine, image, rpmlint, shellcheck, || {
        if !supported || shown {
            return Ok(());
        }
        shown = true;
        // The container's specls ignores the answer.
        let method = "window/workDoneProgress/create".into();
        let create = Request::new(PROGRESS.to_string().into(), method, json!({"token": PROGRESS}));
        Message::Request(create).write(&mut std::io::stdout())?;
        progress(json!({"kind": "begin", "title": format!("Building the image for {image}")}))
    });
    // Also when the build fails, for the editor not to show it forever.
    if shown {
        progress(json!({"kind": "end"}))?;
    }
    let tag = tag?;
    // The macro files differ from an image to another, at the same paths, so each image has its
    // own cache.
    if !args.iter().any(|a| a == "--macro-cache") {
        let cache = cache_dir()?.join(&tag);
        std::fs::create_dir_all(&cache)?;
        args.extend(["--macro-cache".into(), inner(&cache)]);
        mounts.push(cache);
    }
    let mut cmd = command(engine, &tag, &args, mounts)?;
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (Some(mut to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
        bail!("running {engine}: no standard input or output");
    };
    // Its answer to initialize, already given, is dropped.
    Message::Request(initialize).write(&mut to)?;
    initialized.write(&mut to)?;
    let mut from = BufReader::new(from);
    Message::read(&mut from)?;
    std::thread::spawn(move || std::io::copy(&mut input, &mut to));
    // Not with `copy()`, as stdout holds the end of a message until a line end.
    let mut out = std::io::stdout();
    loop {
        let bytes = from.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        out.write_all(bytes)?;
        out.flush()?;
        let read = bytes.len();
        from.consume(read);
    }
    std::process::exit(child.wait()?.code().unwrap_or(1));
}

fn engine() -> Result<&'static str> {
    ["podman", "docker"]
        .into_iter()
        .find(|e| Command::new(e).arg("--version").output().is_ok_and(|o| o.status.success()))
        .context("--container needs podman or docker")
}

/// Runs `specls check` in a container of `image`, with `args`, on `paths`: returns its exit code.
pub fn check(
    image: &str,
    mut args: Vec<String>,
    paths: &[PathBuf],
    mut mounts: Vec<PathBuf>,
    rpmlint: bool,
    shellcheck: bool,
) -> Result<u8> {
    let cwd = std::env::current_dir()?.canonicalize()?;
    args.insert(0, "check".into());
    for path in paths {
        let resolved = path.canonicalize().with_context(|| format!("no {}", path.display()))?;
        // The current directory is shared already.
        match resolved.strip_prefix(&cwd) {
            Ok(inside) => args.push(inner(&Path::new(".").join(inside))),
            Err(_) => {
                args.push(inner(&resolved));
                mounts.push(resolved);
            }
        }
    }
    let engine = engine()?;
    let tag = derived_image(engine, image, rpmlint, shellcheck, || Ok(()))?;
    let status = command(engine, &tag, &args, mounts)?.stdin(Stdio::null()).status()?;
    Ok(status.code().and_then(|code| code.try_into().ok()).unwrap_or(2))
}

/// The command running specls with `args` in a container of the image `tag`: the paths of `mounts`
/// and the current directory are shared at the path that [`inner`] gives.
fn command(engine: &str, tag: &str, args: &[String], mut mounts: Vec<PathBuf>) -> Result<Command> {
    let cwd = std::env::current_dir()?;
    mounts.push(cwd.clone());
    let mut cmd = Command::new(engine);
    cmd.args(["run", "--rm", "-i", "--network=none", "--security-opt", "label=disable"]);
    // Rootless podman's root is the user; docker's is the host's root, but in the virtual machine
    // it runs on macOS and Windows, which gives the files to the user.
    #[cfg(target_os = "linux")]
    if engine == "docker" {
        use std::os::unix::fs::MetadataExt;
        let me = std::fs::metadata("/proc/self")?;
        cmd.args(["--user", &format!("{}:{}", me.uid(), me.gid()), "-e", "HOME=/tmp"]);
    }
    if STATIC {
        let exe = std::env::current_exe()?.canonicalize()?;
        cmd.args(["-v", &format!("{}:/usr/local/bin/specls:ro", exe.display())]);
    }
    // A file is shared by its directory, to see it when it is replaced. The engines refuse to
    // mount two volumes at the same path.
    let dirs: BTreeSet<PathBuf> = mounts
        .iter()
        .filter_map(|path| path.canonicalize().ok())
        .map(|path| if path.is_dir() { path } else { path.parent().unwrap_or(&path).into() })
        .collect();
    cmd.args(dirs.iter().flat_map(|dir| mount(dir)));
    cmd.args(["-w", &inner(&cwd), tag, "specls"]).args(args);
    Ok(cmd)
}

/// The token of the progress of the build, and the id of the request creating it.
const PROGRESS: &str = "specls-image";

/// Tells the editor the progress of the build.
fn progress(value: Value) -> Result<()> {
    let params = json!({"token": PROGRESS, "value": value});
    Message::Notification(Notification::new("$/progress".into(), params))
        .write(&mut std::io::stdout())?;
    Ok(())
}

/// The image derived from `image`, built when it is not, named after the hash of the identifier
/// of `image` and of its setup. `on_build` is called before pulling `image` and before building.
fn derived_image(
    engine: &str,
    image: &str,
    rpmlint: bool,
    shellcheck: bool,
    mut on_build: impl FnMut() -> Result<()>,
) -> Result<String> {
    let inspect = |image: &str| {
        let output = Command::new(engine)
            .args(["image", "inspect", "--format", "{{.Id}}", image])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let id = match inspect(image) {
        Some(id) => id,
        None => {
            on_build()?;
            run(Command::new(engine).args(["pull", image]))?;
            inspect(image).context(format!("no image {image}"))?
        }
    };
    let linter = if rpmlint { "$(command -v rpmlint >/dev/null || echo rpmlint) " } else { "" };
    let checker =
        if shellcheck { "$(command -v shellcheck >/dev/null || echo ShellCheck) " } else { "" };
    let need = format!("\"{linter}{checker}$(command -v rpmspec >/dev/null || echo rpm-build)\"");
    let mut labels =
        vec![format!("label=specls.base={image}"), format!("label=specls.rpmlint={rpmlint}")];
    // Not on the images without shellcheck, which keep their name.
    let mut label = format!("specls.base=\"{image}\" specls.rpmlint={rpmlint}");
    if shellcheck {
        labels.push("label=specls.shellcheck=true".into());
        label.push_str(" specls.shellcheck=true");
    }
    let mut containerfile =
        format!("FROM {image}\nLABEL {label}\nRUN need={need}; {SETUP}\nRUN {}\n", manual());
    if shellcheck {
        containerfile.push_str(&format!("RUN {SHELLCHECK}\n"));
    }
    if !STATIC {
        containerfile.push_str(&format!("RUN {SPECLS}\n"));
    }
    let mut hasher = DefaultHasher::new();
    (&id, &containerfile).hash(&mut hasher);
    let tag = format!("specls-{:016x}", hasher.finish());
    if inspect(&tag).is_none() {
        on_build()?;
        eprintln!("specls: building {tag} from {image}");
        let dir = std::env::temp_dir().join(format!("{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("Containerfile"), containerfile)?;
        let built = run(Command::new(engine)
            .args(["build", "-t", &tag, "-f"])
            .arg(dir.join("Containerfile"))
            .arg(&dir));
        std::fs::remove_dir_all(&dir)?;
        built?;
        // The images derived before from the same image, when it or the setup changed, are
        // removed, unless a container runs them.
        let old = Command::new(engine)
            .args(["images", "--format", "{{.Repository}}:{{.Tag}}"])
            .args(labels.iter().flat_map(|label| ["--filter", label]))
            .output()?;
        for name in String::from_utf8_lossy(&old.stdout).lines().filter(|name| !name.contains(&tag))
        {
            let _ = Command::new(engine).args(["rmi", name]).output();
        }
    }
    Ok(tag)
}

/// Runs `cmd`, with its output on stderr, as stdout is the editor's.
fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd.stdout(std::io::stderr()).status()?;
    if !status.success() {
        bail!("{cmd:?} failed: {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paths_of_windows_are_those_of_the_uris_in_the_container() {
        assert_eq!(from_windows(r"C:\src\foo"), "/C:/src/foo");
        assert_eq!(from_windows(r"\\?\C:\src\foo"), "/C:/src/foo");
        assert_eq!(from_windows(r"lint\foo.toml"), "lint/foo.toml");
    }

    #[test]
    fn a_directory_is_mounted_where_the_editor_names_it() {
        let mounted = mount(Path::new(if cfg!(windows) { r"\\?\C:\a b" } else { "/a, b" }));
        let expected: &[&str] = if cfg!(windows) {
            &[
                r#"--mount=type=bind,"source=C:\a b","target=/c:/a b""#,
                r#"--mount=type=bind,"source=C:\a b","target=/C:/a b""#,
            ]
        } else {
            &[r#"--mount=type=bind,"source=/a, b","target=/a, b""#]
        };
        assert_eq!(mounted, expected);
    }
}
