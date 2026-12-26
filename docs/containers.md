# In containers

specls works on the system it runs in: it uses the macros of rpm, its macro path, the linter and its configuration. To
work on the specs of another distribution, `--container IMAGE` runs specls in a container of `IMAGE`, an image of that
distribution:

```sh
specls --container registry.fedoraproject.org/fedora:45
```

specls uses podman, or docker when podman is not installed. On macOS and Windows, start the virtual machine of podman
first, with `podman machine start`, or Docker Desktop.

To check specs in a container without an editor, use
[`specls check --container IMAGE`](diagnostics.md#checking-specs-without-an-editor).

## The image

At its first run, specls builds an image from `IMAGE`, with the package manager of `IMAGE`: dnf, yum or zypper. It
installs rpmlint, ShellCheck, rpm-build and rpm's manual, when `IMAGE` lacks them, and fills the cache of the
repositories, for the completion of the package names and `package-not-found`. It also installs the packages named
`*-rpm-macros` or `*-srpm-macros`, like `python3-rpm-macros`, for the macros of the build dependencies, like
`%py3_build`, but not `flatpak-rpm-macros`, which changes `%dist`. specls installs them without their dependencies,
which may be whole toolchains, like golang or R: only their macro files matter.

This takes about a minute. specls answers the editor at once, so the editor doesn't give up, and serves the specs once
the image is ready. Meanwhile, the editors that support it, like Helix and VS Code, show that specls is building the
image. Run in a terminal, the command only builds the image. specls builds the image again when `IMAGE` changes, like
after a `podman pull`, and then removes the previous one.

When the distribution has no ShellCheck, or one too old, like XCP-ng 8.3, specls downloads the static binary of a
shellcheck release from GitHub, on x86_64 and aarch64, and checks its checksum. `--no-shellcheck` installs none.

The specls of the container is the static binary of the releases. When yours is another one, on macOS, on Windows or from
the package of a distribution, specls downloads the one of the same version from GitHub, on x86_64 and aarch64.

rpm's manual comes from the rpm package with dnf. When the image still has none, like those of openSUSE, EL9 and XCP-ng
8.3, specls downloads the one of the closest version of rpm from GitHub.

## EPEL and CRB

The images of AlmaLinux, Rocky Linux and CentOS Stream don't enable EPEL, nor all of them CRB, the repositories of many
build dependencies. Without them, specls reports these dependencies with `package-not-found`. On version 10, specls
enables them only to install rpmlint, which is in EPEL. If you build with them, make an image that enables both from
this `Containerfile`:

```dockerfile
FROM docker.io/library/almalinux:10
RUN dnf -y install epel-release 'dnf-command(config-manager)' && dnf config-manager --set-enabled crb
```

```sh
podman build -t almalinux-epel:10 .
specls --container localhost/almalinux-epel:10
```

## What the container sees

The container runs with your rights on the files, and without network. specls mounts in it, at the same path as on the
host, or at `/C:/src` for `C:\src` on Windows:

- the root of the workspace, where the editor starts specls;
- the files and directories of its options, like `--rpmlint-config`;
- the directory of `--macro-cache`, so go to definition opens the macro files of the container. By default, it is a
  directory of `~/.cache/specls` named after the derived image, as each image has its own macro files;
- its own binary, read-only, when it is static.

## What the container protects

The container keeps the code of the specs that rpm runs away from the rest of your system, and from the network. It
doesn't protect the workspace.

The container can write in the directories it mounts: specls writes the filters of the suppressed findings beside the
specs, or in `--rpmlintrc-dir`, and the macro files in `--macro-cache`. The code of a spec that rpm runs can therefore
change the files of the workspace, like the other specs, or those of the options. It runs as the linter has rpm parse the
spec, and as `rpmspec -P` shows what rpm expands a macro to, unless `--no-expand` turns the expansion off. The
container is meant to reproduce the system of a distribution, and to protect the host from the specs, not the
project. Outside a container, specls runs no code of the specs by default, unless you choose a linter with
`--linter`, or the expansion with `--expand`.

## Limits

- When the repositories of `IMAGE` don't have rpmlint, like those of XCP-ng 8.3, specls runs without linter, unless
  `IMAGE` has it.
- The packages of the repositories come from dnf or yum: with zypper, there are none.
- With an rpm older than 4.18.2, like those of EL9 and XCP-ng 8.3, the hover shows the manual of 4.18.2, and says so.
- On Windows, specls doesn't mount the network paths, like those of WSL, `\\wsl.localhost\`: run specls in WSL for
  them.

## In the editors

With Helix, in the `languages.toml` of the project, in `.helix`:

```toml
[language-server.specls]
command = "specls"
args = ["--container", "registry.fedoraproject.org/fedora:45"]
```

With VS Code, in the `.vscode/settings.json` of the project:

```json
{
  "specls.container": "registry.fedoraproject.org/fedora:45"
}
```
