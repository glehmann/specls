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
  <a href="#checking-specs-in-ci">CI</a> ·
  <a href="#options">Options</a> ·
  <a href="#in-containers">Containers</a> ·
  <a href="#documentation">Documentation</a>
</p>

specls catches mistakes in RPM spec files as you type. Jump from a `BuildRequires` entry to the spec that builds the
package, hover over a macro to see its value, or bump the release and add a changelog entry in one action.

Use the [VS Code extension](editor/vscode/README.md), run specls in any editor that supports LSP, or check specs
from the command line with [`specls check`](#checking-specs-in-ci).

![The LZ4 spec with inactive branches faded, an undefined macro underlined and a hover showing two definitions of %{_libdir}](docs/screenshot.png)

*specls flags the typo `%{_libdri}` in `%build`. Hovering over `%{_libdir}` in `%install` shows that RPM expands it to `/app/lib64`.*

## Highlights

- **Catch mistakes before you build.** Spot undefined macros, unapplied patches and duplicate dependencies without
  saving the file. You can also run rpmlint, rpmcrab or ShellCheck [as you type](#diagnostics).
- **Complete your spec.** Get suggestions for tags, sections, macros, architectures and package names. Type
  `%autosetup -` to see which options the macro accepts.
- **Add sources and patches.** Request completion after `Source0:` or `Patch0:` to list undeclared files beside
  the spec or in `../SOURCES`. Hover over a patch to see which files it changes.
- **Write SPDX license expressions.** Complete identifiers, operators and exceptions in `License:`. A quick fix replaces
  `GPLv2` with `GPL-2.0-only`. For an ambiguous name like `BSD`, you choose the license.
- **Trace a macro.** See its value inline and jump to its definition in your spec or RPM's system macro files.
- **Follow dependencies across specs.** Use Call Hierarchy to see which packages in
  [your workspace](#choosing-a-workspace) may need a rebuild after a change.
- **See what the build skips.** specls fades inactive `%if` branches. Hover over one to find out why.
- **Rename a subpackage.** Update its sections and dependencies throughout the spec in one edit.
- **Apply [quick fixes](docs/features.md#code-actions).** Correct typos in package and macro names, remove duplicate
  entries or apply ShellCheck's suggested edits.
- **Target another distribution.** Use its macros, linter and package repositories [in a container](#in-containers).

> [!NOTE]
> Outside a container, specls doesn't run rpmlint or expand macros on hover unless you ask it to.
>
> If you trust your specs, enable linting with `--linter rpmlint` or `--linter rpmcrab`. Both options also enable macro
> expansion on hover. Use `--expand` alone to enable macro expansion without linting.
>
> These features are opt-in because RPM runs a spec's shell and Lua code when it parses it, and specls checks all the
> specs in the workspace, not only the open ones. In a container, that code has no network access but can modify files
> in your workspace.

## Getting started

### Install

- **VS Code:** Install the extension from the [Marketplace](https://marketplace.visualstudio.com/items?itemName=specls.specls)
  or [Open VSX](https://open-vsx.org/extension/specls/specls). It includes the server for Linux, macOS and Windows.
  See the [VS Code setup instructions](editor/vscode/README.md#getting-started).

- **Fedora 43, 44, 45 and Rawhide:** Install from [COPR](https://copr.fedorainfracloud.org/coprs/glehmann/specls/):

  ```sh
  sudo dnf copr enable glehmann/specls
  sudo dnf install specls
  ```

- **openSUSE Tumbleweed and Leap 16.1:** Install from [OBS](https://build.opensuse.org/package/show/home:glehmann/specls).
  For Leap, replace `openSUSE_Tumbleweed` with `16.1`:

  ```sh
  sudo zypper addrepo https://download.opensuse.org/repositories/home:/glehmann/openSUSE_Tumbleweed/home:glehmann.repo
  sudo zypper install specls
  ```

- **Cargo:** Run `cargo install specls` to build from source or `cargo binstall specls` to download the binary.

- **Binary:** Download the one for Linux, macOS or Windows from the [releases](https://github.com/glehmann/specls/releases).

On **macOS**, install Podman or Docker too, and run specls [in a container](#in-containers) of the distribution you
target. The container has the RPM tools that your system lacks.

On **Windows**, it depends on where your specs are:

- **In WSL:** Install specls in WSL, as on Linux. Then run Neovim, Helix or Emacs in WSL, or open the folder from
  Windows with the [WSL extension of VS Code](https://code.visualstudio.com/docs/remote/wsl) or the
  [WSL support of Zed](https://zed.dev/docs/remote-development#wsl-support).
- **On a Windows drive:** Install Podman or Docker, and run specls in a container, as on macOS.

specls uses `rpm` to read system macros. Outside a container, you can also install these optional tools: ShellCheck to
check shell scripts, rpmlint or rpmcrab for more diagnostics, and `rpmspec`, from `rpm-build`, for macro expansion.
With `--container`, specls installs ShellCheck, rpmlint and `rpm-build` in the image for you. The Fedora and openSUSE
packages recommend rpmlint. If a tool that specls needs is missing, it tells you at startup and continues without it.

### Configure your editor

For **Helix**, add this to `languages.toml`:

```toml
[language-server.specls]
command = "specls"

[[language]]
name = "rpmspec"
language-servers = ["specls"]
```

- To run rpmlint on trusted specs, add `args = ["--linter", "rpmlint"]` under `[language-server.specls]`.
- To see macro values inline, set `display-inlay-hints = true` under `[editor.lsp]` in `config.toml`.

Go to Definition can take you into RPM's macro files. To keep using specls there, add this to `languages.toml` too:

```toml
[[language]]
name = "rpm-macros"
scope = "source.rpm-macros"
file-types = [{ glob = "rpm/**/macros" }, { glob = "rpm/**/macros.*" }, { glob = ".rpmmacros" }]
comment-token = "#"
language-servers = ["specls"]
```

For **Neovim** 0.12 or later, add this to `init.lua`. Neovim has no filetype for RPM's macro files, so the first
lines give them one:

```lua
vim.filetype.add({
  filename = { ['.rpmmacros'] = 'rpmmacros' },
  pattern = {
    ['.*/rpm/.*'] = function(path)
      local name = vim.fs.basename(path)
      if name == 'macros' or name:match('^macros%.') then return 'rpmmacros' end
    end,
  },
})

vim.lsp.config('specls', { cmd = { 'specls' }, filetypes = { 'spec', 'rpmmacros' } })
vim.lsp.enable('specls')
```

- To run rpmlint on trusted specs, use `cmd = { 'specls', '--linter', 'rpmlint' }`.
- To see macro values inline, add `vim.lsp.inlay_hint.enable()`.

If you color your specs with [tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec), turn off the
semantic tokens of specls in the specs. specls builds them from the same grammar, so they would only change some colors
a moment after you open a spec. The macro files keep them, because no grammar colors them:

```lua
vim.api.nvim_create_autocmd('LspAttach', {
  callback = function(args)
    local client = vim.lsp.get_client_by_id(args.data.client_id)
    if client.name == 'specls' and vim.bo[args.buf].filetype == 'spec' then
      vim.lsp.semantic_tokens.enable(false, { bufnr = args.buf })
    end
  end,
})
```

For **Emacs** 29 or later, install `rpm-spec-mode` with `M-x package-install`, or on Fedora with
`sudo dnf install emacs-rpm-spec-mode`. Then add this to `init.el`, to start specls with Eglot, the LSP client of Emacs:

```elisp
(with-eval-after-load 'eglot
  (add-to-list 'eglot-server-programs '(rpm-spec-mode . ("specls"))))
(add-hook 'rpm-spec-mode-hook #'eglot-ensure)
```

Open a spec: the echo area tells you that Eglot is connected, and the macros show their values inline. Move to a
finding and run `M-x eglot-code-actions` to fix it.

- To run rpmlint on trusted specs, use `("specls" "--linter" "rpmlint")`.
- To hide the inline values, run `M-x eglot-inlay-hints-mode`.

If you use **lsp-mode** rather than Eglot, add this instead:

```elisp
(with-eval-after-load 'lsp-mode
  (add-to-list 'lsp-language-id-configuration '(rpm-spec-mode . "rpmspec"))
  (lsp-register-client
   (make-lsp-client :new-connection (lsp-stdio-connection '("specls"))
                    :activation-fn (lsp-activate-on "rpmspec")
                    :server-id 'specls)))
(add-hook 'rpm-spec-mode-hook #'lsp-deferred)
```

In **other editors**, configure the LSP client to start `specls` for `.spec` files and RPM macro files. It uses
standard input and output.

### Try it

Open [docs/demo.spec](docs/demo.spec) in your editor:

- Hover over `%{version}` in `Source0` to see `1.10.0`. specls reads simple values like this without running RPM.
- Hover over `BSD-2-Clause` in `License:` to see the full name, license category and a link to the license text.
- Try the quick fix on the second `BuildRequires: gcc` line to remove the duplicate.
- Type `%` on a new line in `%files` to see directives with examples, like `%config(noreplace) %{_sysconfdir}/foo.conf`.

To see the diagnostics in a terminal, run `specls check docs/demo.spec` from the root of this repository.

## Choosing a workspace

Open the directory that contains the packages you want to work on. This can be a single repository or the parent
directory of several repositories, like `rpms/` here:

```
rpms/
├── curl/SPECS/curl.spec
├── openssl/SPECS/openssl.spec
└── zlib/zlib.spec
```

- In **VS Code**, run `code rpms`.
- For **Helix**, mark `rpms/` as the workspace root by creating an empty `.helix` directory there:

  ```sh
  cd rpms
  mkdir -p .helix
  hx .
  ```

specls now checks all three specs, even if you only open `curl.spec`. Try Go to Definition on `openssl-devel`
in a `BuildRequires` line to jump to `openssl.spec`. Go to References lists the specs that depend on `openssl-devel`.

To follow dependencies one level at a time, open Call Hierarchy on `Name: openssl` in `openssl.spec`. Incoming calls
show the specs that require any package it builds. Outgoing calls show the specs that provide its dependencies.
Start on the `devel` subpackage instead to limit incoming calls to specs that require `openssl-devel`.

specls reads unopened specs from disk. If your `openssl` checkout is out of date, update it or open just `rpms/curl/`.

At startup, specls looks for `.spec` files up to three directories below the workspace root. It skips hidden
directories and the build directories `target`, `BUILD` and `BUILDROOT`.

## In containers

To edit a spec for another distribution, start specls with that distribution's image. For example, to target Fedora 45:

```sh
specls --container registry.fedoraproject.org/fedora:45
```

Use the image of the distribution you target:

| Distribution | Image |
| --- | --- |
| Fedora 45 | `registry.fedoraproject.org/fedora:45` |
| openSUSE Tumbleweed | `registry.opensuse.org/opensuse/tumbleweed:latest` |
| openSUSE Leap 16.1 | `registry.opensuse.org/opensuse/leap:16.1` |
| Mageia 10 | `docker.io/library/mageia:10` |
| AlmaLinux 10 | `docker.io/library/almalinux:10` |
| Rocky Linux 10 | `quay.io/rockylinux/rockylinux:10` |
| CentOS Stream 10 | `quay.io/centos/centos:stream10` |
| Amazon Linux 2023 | `public.ecr.aws/amazonlinux/amazonlinux:2023` |
| openEuler 24.03 LTS | `docker.io/openeuler/openeuler:24.03-lts-sp4` |
| XCP-ng 8.3 | `ghcr.io/xcp-ng/xcp-ng-build-env:8.3` |

specls can't check dependencies against the openSUSE repositories, and XCP-ng 8.3 has no rpmlint package. On
AlmaLinux, Rocky Linux and CentOS Stream, many build dependencies come from EPEL and CRB.
See [how to enable them](docs/containers.md#epel-and-crb).

You'll need Podman or Docker, on Linux, macOS or Windows. specls builds the image on first use, which takes about a
minute, then reuses it.

In a terminal, this command just prepares the image. Use the same command in your editor to see how Fedora expands
macros, which `%if` branches it skips and whether its repositories provide your dependencies.

The container runs without network access but can modify your workspace. See [Containers](docs/containers.md) for
Helix and VS Code examples, mounted directories and distribution-specific limits.

## Diagnostics

**specls** reports syntax errors immediately, even without an external linter. It also checks macros, patches,
dependencies and `%files` entries. Without rpmlint, specls catches common RPM warnings such as a second `Summary`
or an invalid changelog date.

specls also fades lines that RPM no longer needs, such as a `BuildRoot` tag, `rm -rf %{buildroot}` at the start of
`%install` or a `%defattr` that repeats the defaults. A quick fix removes each redundant line.

To check whether your dependencies are available, use [a container](#in-containers) or supply a package list with
[`--packages FILE`](#options). With package data available, specls checks names and versions against both the
repositories and your workspace. When you rename a package or change its version, specls rechecks the specs that
require it, even if they're closed.

**[ShellCheck](https://www.shellcheck.net/)** checks build sections and shell scriptlets when installed. specls masks
RPM macros and skips inactive branches so warnings point to the right lines in your spec.

**[rpmlint](https://github.com/rpm-software-management/rpmlint)** and **[rpmcrab](https://github.com/plusky/rpmcrab)**
check unsaved changes and load `rpmlintrc` files from the spec's directory. By default, specls runs rpmlint in a
container and neither linter outside one.

To hide individual diagnostics, repeat `--ignore` for each code, for example `--ignore unused-macro --ignore SC2086`.
The [diagnostics reference](docs/diagnostics.md) lists the codes, explains when each check applies and describes
the available quick fixes.

## Checking specs in CI

Run `specls check` at the repository root to check the specs in the current directory and up to three directories
below it. To use Fedora 45's macros, repositories and rpmlint, run:

```sh
specls check --container registry.fedoraproject.org/fedora:45
```

specls prints a line for each finding, then a summary:

```
curl/curl.spec:12:16: error: package-not-found opensl-devel
curl/curl.spec:31:1: hint: unused-macro %{with_http3}
1 spec checked: 1 error, 0 warnings
```

The command fails when it finds an error, like this missing package. Add `--strict` to fail on warnings too. To accept a
finding, pass its code to `--ignore`, like `--ignore unused-macro`.

To see the findings as comments on a pull request, give them to [reviewdog](https://github.com/reviewdog/reviewdog),
which only comments on the lines that the pull request changes. In a GitHub workflow that installs specls and
[reviewdog](https://github.com/reviewdog/action-setup):

```yaml
permissions:
  contents: read
  pull-requests: write
steps:
  # ...
  - run: |
      specls check --container registry.fedoraproject.org/fedora:45 --format rdjsonl > findings || [ $? = 1 ]
      reviewdog -f=rdjsonl -name=specls -reporter=github-pr-review -fail-level=error < findings
    env:
      REVIEWDOG_GITHUB_API_TOKEN: ${{ secrets.GITHUB_TOKEN }}
```

The job fails when a changed line has an error, or when specls can't check the specs, which `[ $? = 1 ]` tells from the
errors it finds in the other lines.

For GitLab, use `-reporter=gitlab-mr-discussion`, and the token that reviewdog's documentation describes.

Pass files or directories to check a subset, for example `specls check curl/curl.spec`. Stay at the repository root
so dependency checks can still find packages built by the other specs.

If your CI job already runs in a Podman or Docker container of the target distribution, install specls, rpmlint and
ShellCheck there and omit `--container`. For dependency checks, populate the DNF or YUM cache first or pass
`--packages FILE`. A missing tool alone won't fail the job.
See [exit codes and output](docs/diagnostics.md#checking-specs-without-an-editor).

## Options

```
specls check [--strict] [--format text|rdjsonl] [OPTIONS] [PATH]...
specls [--macro-cache DIR] [--spec-doc FILE] [--linter rpmlint|rpmcrab|none]
       [--rpmlint-config PATH] [--rpmlintrc-dir DIR] [--packages FILE] [--no-bump]
       [--no-shellcheck] [--no-checks] [--ignore CODE]... [--alt-linux auto|accept|reject]
       [--expand | --no-expand] [--container IMAGE] [--version]
```

| Option | What it does |
| --- | --- |
| `--linter NAME` | Choose `rpmlint`, `rpmcrab` or `none`. The default is `rpmlint` in a container and `none` elsewhere. |
| `--no-shellcheck` | Skip ShellCheck. |
| `--no-checks` | Disable built-in checks except for syntax errors, `alt-linux-only` and inactive branches. |
| `--ignore CODE` | Hide a diagnostic from any source. Repeat for each code. |
| `--alt-linux MODE` | `accept` or `reject` the syntax that only ALT Linux's RPM reads, like `%if_with`. The default, `auto`, accepts it on ALT Linux and in specs whose release starts with `alt`. |
| `--expand`, `--no-expand` | Enable or disable RPM expansion on hover and in the expanded spec view. Expansion runs spec code. |
| `--no-bump` | Hide release bump actions if another tool manages your releases. |
| `--container IMAGE` | Run specls [in a container](#in-containers) based on `IMAGE`. |
| `--packages FILE` | Read package data from `FILE` for completion, hover and the checks of the dependencies. |
| `--rpmlint-config PATH` | Add a linter configuration file, or a directory of `*.toml` files. |
| `--rpmlintrc-dir DIR` | Load `DIR/<package>.rpmlintrc` after the filters in the spec's directory. |
| `--macro-cache DIR` | Copy RPM macro files to `DIR` so your editor can open them with Go to Definition. |
| `--spec-doc FILE` | Use `FILE`, a copy of RPM's `spec.md`, for hover help. By default, specls uses [RPM's manual](#rpms-manual). |
| `--strict` | Make `specls check` fail on warnings too. |
| `--format FORMAT` | Have `specls check` print `text`, the default, or `rdjsonl`, the JSON lines of reviewdog. |
| `--version` | Print the specls version and exit. |

By default, specls asks RPM to expand macros if you're in a container or using rpmlint or rpmcrab.
`--no-expand` disables expansion in the editor, but the linter still runs spec code.

By default, specls queries the DNF or YUM cache once, without refreshing it. To supply your own package list, pass
`--packages FILE`. Save the output of `dnf repoquery` with the query format
`%{name}<tab>%{evr}<tab>%{summary}<tab>%{provides}\n`. Replace each `<tab>` with a literal tab because DNF5 doesn't
interpret `\t`. Don't pass `--latest-limit`: specls needs all the versions to check dependencies like `cmake < 4`.
specls reloads the file when it changes.

With `--rpmlintrc-dir`, specls takes the package name from the directory containing the spec. For example, if you
suppress a warning in `foo/foo.spec`, specls writes the filter to `DIR/foo.rpmlintrc`.

With `--container`, specls keeps a separate macro cache for each image under `~/.cache/specls`. Use `--macro-cache DIR`
to choose a different location. The cache preserves the original directory structure and has the same path on the
host and in the container.

specls accepts `--stdio` for editors that pass it explicitly. Standard input and output are the only transport.

### RPM's manual

Hover over `Name:` or `%prep` to read the relevant section of RPM's manual. specls adds descriptions and examples
for keywords the manual skips or only lists, such as `%global`, `%autosetup` and `%post`.

If the manual isn't installed, specls uses `curl` to download it from RPM's GitHub repository and caches it in
`~/.cache/specls` or `%LOCALAPPDATA%\specls` on Windows. To avoid the download, pass your own copy with `--spec-doc FILE`.

specls looks for the manual that matches your RPM version. For versions before 4.18.2, it uses the more complete
4.18.2 manual. Without RPM, it uses the 6.1.0 manual. When the versions differ, the hover shows the manual's version.

## Documentation

- [Diagnostics](docs/diagnostics.md): built-in checks, external linters, exceptions and quick fixes.
- [Features](docs/features.md): completion, hover, navigation, code actions and highlighting.
- [Containers](docs/containers.md): image setup, file access and distribution-specific limits.
- [VS Code](editor/vscode/README.md): installation, shortcuts and settings.
- [Building and releasing](docs/building.md): static builds, the parser, RPM packaging and releases.

## Building

```sh
cargo build --release
```

For a static x86_64 binary you can use with `--container`:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl
```

The parser in `grammar/` comes from [a fork](https://gitlab.com/gleh/tree-sitter-rpmspec/-/tree/rpmls) of
[tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec) with the grammar fixes specls needs.

## License

specls uses the [MIT license](LICENSE).
