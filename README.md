<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/specls-logo-dark.png">
    <img alt="specls" src="docs/specls-logo-light.png" width="500">
  </picture>
</h1>

<p align="center"><b>A language server for RPM spec files</b></p>

<p align="center">
  <a href="https://github.com/glehmann/specls/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/glehmann/specls/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://crates.io/crates/specls"><img alt="crates.io" src="https://img.shields.io/crates/v/specls"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
</p>

<p align="center">
  <a href="#getting-started">Install</a> ·
  <a href="editor/vscode/README.md">VS Code</a> ·
  <a href="#options">Options</a> ·
  <a href="#in-containers">Containers</a> ·
  <a href="#documentation">Documentation</a>
</p>

specls is a language server for RPM spec files. It catches mistakes as you type, completes macros and package names, and
takes you from a dependency to the spec that builds it. Hover over a macro to see its value, rename a subpackage across
its sections, or bump the release with its changelog entry in one action. It works in any editor that speaks LSP, and
comes as an extension for VS Code.

![A finding of rpmlint and its explanation, in Helix](docs/screenshot.png)

## Highlights

- **Catch mistakes as you type.** specls reports undefined macros, patches that are missing or not applied, duplicate
  dependencies and files, and dependencies that no package provides.
  [rpmlint](https://github.com/rpm-software-management/rpmlint) or [rpmcrab](https://github.com/plusky/rpmcrab), and
  [shellcheck](https://www.shellcheck.net/), check the buffer without you saving it.
- **Complete your spec.** specls completes tags, sections, macros, architectures, the options of macros like
  `%autosetup -p1`, and package names.
- **Understand the macros.** specls shows their values inline, and their definitions on hover, even in rpm's macro
  files, where go to definition leads too.
- **Navigate your packages.** Go from a dependency to the spec that builds it, find the specs that depend on a package,
  and rename macros and subpackages.
- **See what the build skips.** specls fades the branches of the conditionals that are inactive, and tells why on hover.
- **Fix common problems.** Apply quick fixes, declare patch files, remove duplicates, add changelog entries and bump the
  release.
- **Work on another distribution.** Run specls in a container of the target distribution, with its macros, its linter
  and its repositories.

> [!WARNING]
> By default, specls runs rpmlint and expands macros on hover only when running in a container.
>
> Both linters, rpmlint and rpmcrab, rely on RPM to parse specs. Parsing a spec, whether to lint it or expand its
> macros, runs its shell and Lua code. specls lints specs as you type and scans the entire workspace at startup,
> including specs you haven't opened. The container has no network access but can modify files in your workspace.
>
> If you trust your specs, you can enable linting outside a container with `--linter rpmlint` or `--linter rpmcrab`.
> Both options also enable macro expansion on hover. Use `--expand` alone to enable macro expansion without linting.

## Getting started

### Install

- **VS Code**: install the specls extension from the
  [Marketplace](https://marketplace.visualstudio.com/items?itemName=specls.specls) or [Open
  VSX](https://open-vsx.org/extension/specls/specls). It includes the specls binary for Linux, on x86_64 and arm64. See
  [its README](editor/vscode/README.md).

- **Fedora** 43, 44, 45 and rawhide, from [COPR](https://copr.fedorainfracloud.org/coprs/glehmann/specls/):

  ```sh
  sudo dnf copr enable glehmann/specls
  sudo dnf install specls
  ```

- **openSUSE** Tumbleweed and Leap 16.1, from [OBS](https://build.opensuse.org/package/show/home:glehmann/specls). For
  Leap, replace `openSUSE_Tumbleweed` with `16.1`:

  ```sh
  sudo zypper addrepo https://download.opensuse.org/repositories/home:/glehmann/openSUSE_Tumbleweed/home:glehmann.repo
  sudo zypper install specls
  ```

- **Cargo**: `cargo install specls`, or `cargo binstall specls`, which downloads the static binary of the release
  instead of building it.

- **Static binary**: download it from the [releases](https://github.com/glehmann/specls/releases). It runs in containers
  of any distribution.

specls runs `rpm` for the macros of the system, a linter, and shellcheck for the scripts. The linter is rpmlint in a
container. Outside one, specls runs no linter by default, as the linters run the code of the specs: `--linter rpmlint`
or `--linter rpmcrab` lints the specs you trust. The packages of Fedora and openSUSE recommend rpmlint. At startup,
specls tells which of these tools it doesn't find, and does without them.

### Configure your editor

With Helix, in `languages.toml`:

```toml
[language-server.specls]
command = "specls"

[[language]]
name = "rpmspec"
language-servers = ["specls"]
```

To lint the specs you trust with rpmlint, add `args = ["--linter", "rpmlint"]` to `[language-server.specls]`. Helix
shows the inlay hints with `display-inlay-hints = true` in `[editor.lsp]`. To use specls in rpm's macro files too, where
go to definition leads, add:

```toml
[[language]]
name = "rpm-macros"
scope = "source.rpm-macros"
file-types = [{ glob = "rpm/**/macros" }, { glob = "rpm/**/macros.*" }, { glob = ".rpmmacros" }]
comment-token = "#"
language-servers = ["specls"]
```

Other editors start `specls` for the spec files, and for rpm's macro files: it speaks LSP on its standard input and
output.

### Try it

Open a spec, hover over `%{version}` to see its value, or type `%{` to see the macros. The findings appear as you type.
[docs/demo.spec](docs/demo.spec) is a small spec with a few mistakes to try specls on.

## In containers

Editing a spec for another distribution? Run specls in a container of that distribution, with its macros, its linter and
its repositories:

```sh
specls --container registry.fedoraproject.org/fedora:45
```

specls builds an image from it at its first run, in about a minute, and uses it afterwards. In the container, specls
lints with rpmlint, shows what rpm expands the macros to, checks the dependencies against the repositories of the
distribution, and fades the branches that its build skips. It needs podman or docker, and a static specls binary, like
those of the releases and of the VS Code extension.

The container has no network, but it can write in the workspace. See [Containers](docs/containers.md) for what it
installs and mounts, its limits, and how to set it in Helix and VS Code.

## Diagnostics

The findings come from three sources:

- **The linter**: rpmlint or rpmcrab has rpm parse the spec, in about 0.2 s. specls runs rpmlint by default in a
  container, and no linter outside one. The linter loads the rpmlintrc files beside the spec, and `--rpmlint-config` and
  `--rpmlintrc-dir` add those of the project.
- **shellcheck** checks the build sections and the shell scriptlets. specls replaces the macros and empties the branches
  that the build skips before, so the findings are on the lines of the spec. Install shellcheck to enable it, or turn it
  off with `--no-shellcheck`.
- **specls** checks what the linters don't see: syntax errors, as you type, patches that are missing, not declared or
  not applied, undefined and unused macros, duplicate dependencies, files and locales, and dependencies that no package
  provides. Without rpmlint, specls also reports rpm's warnings about the spec, like a second `Summary` or a wrong
  changelog date.

`--no-checks` turns off the checks of specls, and `--ignore CODE` drops the findings of a code, like `unused-macro` or
`SC2086`. [Diagnostics](docs/diagnostics.md) lists the checks, and tells when each one stays silent.

## Options

```
specls [--macro-cache DIR] [--spec-doc FILE] [--linter rpmlint|rpmcrab|none]
       [--rpmlint-config PATH]... [--rpmlintrc-dir DIR] [--packages FILE] [--no-bump]
       [--no-shellcheck] [--no-checks] [--ignore CODE]... [--expand | --no-expand]
       [--container IMAGE] [--version]
```

  | Option                            | What it does                                                                                                                                                                  |
  | --------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
  | `--linter rpmlint\|rpmcrab\|none` | Chooses the linter: by default, rpmlint in a container, and none outside one. With `none`, no linter runs, and specls reports rpm's warnings itself.                          |
  | `--no-shellcheck`                 | Checks no scripts with shellcheck.                                                                                                                                            |
  | `--no-checks`                     | Turns off the checks of specls. The syntax errors and the inactive branches are still shown.                                                                                  |
  | `--ignore CODE`                   | Drops the findings of `CODE`, whatever their source: specls, the linter or shellcheck. It can be repeated.                                                                    |
  | `--expand`, `--no-expand`         | Has rpm expand the macros on hover and to show the spec as rpm sees it, or not. This runs the code of the spec. By default, specls does it in a container, and with a linter. |
  | `--no-bump`                       | Offers no action that bumps the release, for the tools that bump it their way.                                                                                                |
  | `--container IMAGE`               | Runs specls in a container of `IMAGE`. See [In containers](#in-containers).                                                                                                   |
  | `--packages FILE`                 | Reads the packages of the repositories from `FILE`, for completion, hover and `package-not-found`.                                                                            |
  | `--rpmlint-config PATH`           | Adds a configuration file of the linter, or a directory of them (`-c`).                                                                                                       |
  | `--rpmlintrc-dir DIR`             | Loads the filters of each package from `DIR/<package>.rpmlintrc`, after those beside the spec.                                                                                |
  | `--macro-cache DIR`               | Copies the macro files that go to definition leads to into `DIR`, for the editor to open them from a container.                                                               |
  | `--spec-doc FILE`                 | Reads rpm's manual, `spec.md`, from `FILE`, when it is not installed.                                                                                                         |
  | `--version`                       | Prints the version of specls.                                                                                                                                                 |

- **`--packages FILE`**: the file is the output of `dnf repoquery` with this query format, written with real tabs, as
  dnf5 doesn't read `\t`: `%{name}<tab>%{evr}<tab>%{summary}<tab>%{provides}\n`. specls reads it again when it changes.
  By default, specls runs that query once on the cache of dnf, or else of yum, without refreshing it. The packages are
  then those of the system specls runs in, as of the last run of its package manager.
- **`--rpmlintrc-dir DIR`**: a package is named after the directory of its spec. specls writes the suppressed findings
  in its file.
- **`--macro-cache DIR`**: the files are at their full path in `DIR`. In a container, `DIR` is shared with the host at
  the same path. With `--container`, specls picks a directory of `~/.cache/specls` by default.

`--stdio` is accepted and ignored: stdio is the only transport.

## Documentation

- [Diagnostics](docs/diagnostics.md): the linters, shellcheck, the checks of specls and what they skip.
- [Features](docs/features.md): completion, hover, navigation, code actions and highlighting, in detail.
- [Containers](docs/containers.md): the image, the mounts, what the container protects, and its limits.
- [VS Code](editor/vscode/README.md): the extension and its settings.
- [Building and releasing](docs/building.md): the static build, the grammar, the packages and the releases.

## Building

```sh
cargo build --release
```

To build a static binary, which runs in containers of any distribution:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl
```

specls parses the specs with [tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec), from [a
fork](https://gitlab.com/gleh/tree-sitter-rpmspec/-/tree/rpmls) with the fixes of the grammar that specls relies on. It
is in `grammar/`. See [Building and releasing](docs/building.md) for the packages and the releases.

## License

specls is distributed under the [MIT license](LICENSE).
