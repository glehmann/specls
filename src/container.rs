//! Runs specls in a container of the distribution of the specs, with podman or docker, for its
//! rpm macros, linter and repositories. The container runs an image derived from the given one,
//! with the linter, rpm's manual and the cache of the package manager, built once. specls
//! answers the editor's `initialize` before building it, as editors wait for that answer only so
//! long, then relays the messages to the specls of the container.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufReader, IsTerminal};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use lsp_server::{Message, Notification, Request, Response};
use serde_json::{Value, json};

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
  && { curl -sSfL -o /tmp/shellcheck.tar.gz $u || wget -q -O /tmp/shellcheck.tar.gz $u; } \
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

/// Whether specls runs in a container, of podman or docker: its macros, its linter and its repositories are
/// then those of the distribution of the specs.
/// The cache directory of specls, in `XDG_CACHE_HOME`, else `~/.cache`.
pub fn cache_dir() -> Result<PathBuf> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
    Ok(dir.context("no cache directory: give --macro-cache")?.join("specls"))
}

pub fn inside() -> bool {
    ["/run/.containerenv", "/.dockerenv"].iter().any(|p| std::path::Path::new(p).exists())
}

/// Runs specls in a container of `image`, with `args`, for the editor: the paths of `mounts` and
/// the current directory, the root of the workspace, are shared at the same path.
pub fn serve(
    image: &str,
    mut args: Vec<String>,
    mut mounts: Vec<PathBuf>,
    rpmlint: bool,
    shellcheck: bool,
) -> Result<()> {
    if !cfg!(target_env = "musl") {
        bail!("--container needs a static specls, like the binaries of its releases");
    }
    let engine = ["podman", "docker"]
        .into_iter()
        .find(|e| Command::new(e).arg("--version").output().is_ok_and(|o| o.status.success()))
        .context("--container needs podman or docker")?;
    if std::io::stdin().is_terminal() {
        eprintln!(
            "specls: {} is ready",
            derived_image(engine, image, rpmlint, shellcheck, || Ok(()))?
        );
        return Ok(());
    }
    // The specls of the container is this one, with the same capabilities.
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
        args.extend(["--macro-cache".into(), cache.to_string_lossy().into_owned()]);
        mounts.push(cache);
    }
    let cwd = std::env::current_dir()?;
    mounts.push(cwd.clone());
    let mut cmd = Command::new(engine);
    cmd.args(["run", "--rm", "-i", "--network=none", "--security-opt", "label=disable"]);
    // Rootless podman's root is the user; docker's is the host's root.
    if engine == "docker" {
        let me = std::fs::metadata("/proc/self")?;
        cmd.args(["--user", &format!("{}:{}", me.uid(), me.gid()), "-e", "HOME=/tmp"]);
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    cmd.args(["-v", &format!("{}:/usr/local/bin/specls:ro", exe.display())]);
    // A file is shared by its directory, to see it when it is replaced. The engines refuse to
    // mount two volumes at the same path.
    let dirs: BTreeSet<PathBuf> = mounts
        .iter()
        .filter_map(|path| path.canonicalize().ok())
        .map(|path| if path.is_dir() { path } else { path.parent().unwrap_or(&path).into() })
        .collect();
    for dir in dirs {
        cmd.args(["-v", &format!("{0}:{0}", dir.display())]);
    }
    cmd.args(["-w", &cwd.to_string_lossy(), &tag, "specls"]).args(args);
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
    // Not through `stdout()`, which holds the end of a message until a line end.
    std::io::copy(
        &mut from,
        &mut std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned()?),
    )?;
    std::process::exit(child.wait()?.code().unwrap_or(1));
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
    let mut containerfile = format!("FROM {image}\nLABEL {label}\nRUN need={need}; {SETUP}\n");
    if shellcheck {
        containerfile.push_str(&format!("RUN {SHELLCHECK}\n"));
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
    let status = cmd.stdout(std::io::stderr().as_fd().try_clone_to_owned()?).status()?;
    if !status.success() {
        bail!("{cmd:?} failed: {status}");
    }
    Ok(())
}
