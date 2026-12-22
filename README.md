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

specls brings the comfort of a modern IDE to RPM spec files. It understands the structure of your specs, with the
[tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec) parser: it completes, explains, navigates and
renames their tags, macros, subpackages and dependencies. It also shows the findings of
[rpmlint](https://github.com/rpm-software-management/rpmlint) as you type, and fixes many of them. It works in any
editor that speaks LSP, and comes as an extension for VS Code.

![A finding of rpmlint and its explanation, in Helix](docs/screenshot.png)

## Highlights

- **Lint as you type**: the findings of rpmlint or [rpmcrab](https://github.com/plusky/rpmcrab) appear without saving,
  for the open specs and for all the specs of the workspace. shellcheck checks their scripts.
- **Checks of its own**: specls reports syntax errors, undefined and unused macros, duplicate dependencies and files,
  and patches that are missing, not declared or not applied.
- **Completion**: specls completes tags, sections, macros, architectures, and the package names of the dependencies.
- **Navigation**: go to definition, references and rename work on macros, subpackages and packages, across the specs of
  the workspace.
- **Hover and inlay hints**: specls shows the values of the macros, what rpm expands them to in a container, rpm's
  manual for the tags and sections, rpmlint's explanations, and the version of the dependencies.
- **Code actions**: specls fixes findings, suppresses those you accept, removes unused macros and duplicates, declares
  patch files, adds changelog entries, and bumps the release.
- **Inactive code**: specls fades the branches of the `%if` that the build skips, like rust-analyzer does.
- **Containers**: `--container IMAGE` runs specls in a container of the distribution of your specs, with its macros,
  its linter and its repositories.

> [!WARNING]
> rpmlint, the default linter, has rpm parse the specs, and rpm runs their shell and Lua code. specls lints the specs as
> you type them, and those of the whole workspace when it starts. Outside a container, specls itself never asks rpm to
> expand a spec: it shows the macros from their definitions. In a container, it runs `rpmspec -P` on the spec, whatever
> the linter, to show what rpm expands a macro to on hover, and the spec as rpm sees it. [A
> container](#in-containers) protects the rest of your system, and has no network, but it can write in the workspace.
> For specs you don't trust, use `--linter rpmcrab` outside a container.

## Getting started

### Install

- **VS Code**: install the specls extension from the
  [Marketplace](https://marketplace.visualstudio.com/items?itemName=specls.specls) or
  [Open VSX](https://open-vsx.org/extension/specls/specls). It includes the specls binary for Linux, on x86_64 and
  arm64. See [its README](editor/vscode/README.md) for its settings.
- **Fedora** 43, 44, 45 and rawhide, from [COPR](https://copr.fedorainfracloud.org/coprs/glehmann/specls/):

  ```sh
  sudo dnf copr enable glehmann/specls
  sudo dnf install specls
  ```

- **openSUSE** Tumbleweed and Leap 16.1, from [OBS](https://build.opensuse.org/package/show/home:glehmann/specls).
  For Leap, replace `openSUSE_Tumbleweed` with `16.1`:

  ```sh
  sudo zypper addrepo https://download.opensuse.org/repositories/home:/glehmann/openSUSE_Tumbleweed/home:glehmann.repo
  sudo zypper install specls
  ```

- **Cargo**: `cargo install specls`, or `cargo binstall specls`, which downloads the static binary of the release
  instead of building it.
- **Static binary**: download it from the [releases](https://github.com/glehmann/specls/releases). It runs in
  containers of any distribution.

At run time, specls needs `rpm`, for the macro files, and the linter: `rpmlint`, or `rpmcrab` with `--linter rpmcrab`.
The packages of Fedora and openSUSE recommend `rpmlint`. On Tumbleweed, rpmcrab provides it, in its rpmlint
compatibility mode. At startup, specls asks the editor to show the tools it runs that it doesn't find: `rpm`, `rpmspec`,
the linter and shellcheck. It then runs neither a missing linter, as with `--linter none`, nor a missing shellcheck.

### Configure your editor

With Helix, in `languages.toml`:

```toml
[language-server.specls]
command = "specls"

[[language]]
name = "rpmspec"
language-servers = ["specls"]

# rpm's macro files, where go to definition leads
[[language]]
name = "rpm-macros"
scope = "source.rpm-macros"
file-types = [{ glob = "rpm/**/macros" }, { glob = "rpm/**/macros.*" }, { glob = ".rpmmacros" }]
comment-token = "#"
language-servers = ["specls"]
```

Helix shows the inlay hints with `display-inlay-hints = true` in `[editor.lsp]`.

Other editors start `specls` for the spec files, and for rpm's macro files: it talks LSP on its standard input and
output.

## Features

### Diagnostics

The linter checks the spec 300 ms after its last change, and its findings appear on the lines they are about.

- specls lints the buffer, not the file on disk, so you don't need to save the spec.
- specls also lints all the specs of the workspace, as they are on disk, for the workspace diagnostics of the editor,
  like Helix's `space-D`. It looks for them up to three directories deep, but not in hidden directories and `target`. It
  lints them in the background, after the open specs.
- specls lints the specs again when the editor reports a change of a spec, of an rpmlintrc file or of the
  configuration. This includes changes made outside the editor, like a `git checkout`, when the editor watches the
  files, like Helix does.
- rpmlint loads the rpmlintrc files beside the spec. `--rpmlint-config` and `--rpmlintrc-dir` add the configuration and
  the filters of the project.

The two linters work differently:

| Linter | How specls runs it | Time per spec |
| --- | --- | --- |
| rpmlint, the default | specls copies the buffer in a directory that links to the other files of the spec's directory, for `%include %{SOURCE1}`. rpm parses the spec. | about 0.2 s |
| rpmcrab (`--linter rpmcrab`) | rpmcrab reads the buffer on its standard input, and rpm doesn't parse it (`--no-spec-parse`). | about 0.06 s |

[shellcheck](https://www.shellcheck.net/) checks the shell scripts of the spec: its build sections, like `%build`, and
its scriptlets, but not those whose `-p` names another interpreter, like `-p <lua>`. shellcheck doesn't know rpm's
syntax, so specls changes the scripts first:

- the macros, and the variables that rpm sets, like `$RPM_BUILD_ROOT`, become words of their length. Like rpm, specls
  leaves alone the macros that nothing defines, like the `%s` of `printf '%s'`;
- the lines of the conditionals and of the macro definitions become empty, and so do the branches that the build skips.

The findings are therefore on the lines of the spec. specls turns off those that the replaced macros make up, like the
comparisons of constants, and, in the build sections, SC2164, the `cd` without `|| exit`: rpm runs them with `sh -e`.
shellcheck reads the configuration of the user, like `~/.shellcheckrc` or `SHELLCHECK_OPTS="-e SC2086"`, but not the
one of the project, as it checks copies of the scripts. When shellcheck is not installed, specls says so at startup, and
checks no scripts. `--no-shellcheck` turns the check off. In a container, specls installs the ShellCheck of the
distribution in the image. When the distribution has none, or one too old, like XCP-ng 8.3, specls downloads the static
binary of a shellcheck release from GitHub instead, on x86_64 and aarch64.

specls adds checks of its own, on what the linters don't see:

| Check | What it reports |
| --- | --- |
| Syntax errors | An `%if` without `%endif`, an unclosed `%{`… They appear at once, before the linter. They are warnings, on the first line of the error, because the parser may be wrong where rpm is not. |
| `patch-not-found` | A `Patch` tag whose file is neither beside the spec nor in `../SOURCES`. |
| `patch-not-declared` | A `.patch` or `.diff` file of the spec's directory that neither the spec nor the other files there name. Those files include the patch lists a spec includes. |
| `patch-not-applied` | A numbered patch that no `%patch`, `%{PATCHn}` or `%{P:n}` applies, unless `%autosetup` or `%autopatch` applies them all. |
| `undefined-macro` | A macro that neither the spec, its tags, rpmbuild nor rpm's macro table (`rpm --showrc`) define, like a typo in a name. |
| `unused-macro` | A `%global` or `%define` that nothing uses. specls fades it, and a code action removes it. |
| `duplicate-dependency` | A dependency that a tag of the same kind already gives, with the same version, which rpm merges silently. The `BuildRequires` of the subpackages are those of the whole build. |
| `file-listed-twice` | A file that the same `%files` already lists, by its path, by a directory that holds it, or by a glob, of which rpmbuild warns at the end of the build. |
| `duplicate-locale` | A locale that a `%lang` repeats, of which rpmbuild warns too. |
| `package-not-found` | A dependency that neither the specs of the workspace nor the packages of the repositories provide, like a typo in a name, or a package of another distribution. |

The patch checks skip what they can't be sure of, like sources whose macros are not simple.

`undefined-macro` skips the uses it can't be sure of:

- the uses under a condition, like `%{?name}` or in an `%if`;
- the uses in the arguments of builtins, like `%{expand:}` and `%{lua:}`;
- the uses in the changelog;
- the names of three letters or fewer without braces, as they may be formats that rpm leaves alone, like
  `date +%Y%m%d`;
- the whole spec when it defines macros in other files or with code, like with `%include` or `rpm.define()`.

`unused-macro` skips the macros that rpm may read: those that rpm defines, that its macros or its Lua modules name, like
`%{forgeurl}` for `%forgemeta`, and those that start with `_`, like `%{_lto_cflags}`. It skips the whole spec when it
has undefined macros, as their package may read the macros of the spec, and when it defines macros in other files or
with code. Only rpm reads the macros: a tool that reads the spec itself may still use them.

The duplicates in the branches of a conditional that exclude each other, like `%if` and `%else`, are not duplicates.
`file-listed-twice` expands the paths with the simple macros of the spec and those of rpm, and skips the paths with
other macros. It skips `%exclude`, which is meant to repeat a path, and the `%files` sections that hold the header of
another in a conditional, as their lines may belong to either package. Its paths are those of the system specls runs
in, like the macros: on Fedora 42 and later, `%{_sbindir}` is `/usr/bin`, so `%{_sbindir}/foo` and `%{_bindir}/foo`
are the same file there, but not on the distributions before.

The macros are those of the system specls runs in. specls therefore reports as undefined the macros of the packages that
are not installed, and those given to `rpmbuild` with `--define`. When a package of the repositories defines the macro,
like `python3-rpm-macros` defines `%py3_build`, the warning becomes a hint that names the package. specls knows these
packages from their `rpm_macro()` provides, which the packages of Fedora, EL10 and openSUSE declare, but not those of
EL9 or older. Like `package-not-found`, this needs a container or `--packages`, and with openSUSE, only `--packages` gives
the packages.

`package-not-found` runs only when the packages are those of the distribution of the specs: in a container, or with
`--packages`. The repositories of the host may be those of another distribution. The check skips:

- the names that the repositories don't list, like files, or that specs don't require by hand, like libraries;
- the names with macros that are not simple;
- the dependencies in the branches of conditionals that the build skips;
- the whole spec when there are no packages, like in a container without the cache of its package manager.

rpmlint has rpm parse the spec, and reports the warnings of rpm as `specfile-warning`. When rpmlint doesn't run, because
the linter is rpmcrab or rpmlint isn't installed, specls reports these warnings itself, from the spec's text, without
running its code:

| Check | What it reports |
| --- | --- |
| `second-tag` | A `Summary`, `Group`, `License`, `Vendor`, `Distribution` or `Packager` that the package already gives, in the same language. |
| `prereq-use`, `buildprereq-use` | The deprecated `PreReq` and `BuildPrereq` tags. |
| `unversioned-explicit-obsoletes` | An `Obsoletes` without a version, which obsoletes all the versions of the package. |
| `obsoletes-greater-than` | An `Obsoletes` with `>` or `>=`, which obsoletes the newer versions too. |
| `multiple-files-sections` | A second `%files` for the same package: rpm keeps only the last one. |
| `bogus-changelog-date` | A changelog date whose day of the week is wrong, or whose day is not in its month. Like rpm, specls stops after the first entry older than `%_changelog_trimage` before the newest one, which is two years on Fedora. |
| `macro-in-comment` | A comment in which rpm expands a macro, like `# %global foo 1`, which defines `foo`. rpm expands them in the preamble, in `%description`, in `%files` and in `%changelog`, but not in the scripts. |

specls reports each `Obsoletes` dependency, where rpm reports only the last one of its line. Like the duplicates, the tags
and sections in the branches of a conditional that exclude each other are not repeated.

### Completion

specls completes only what can be written where the cursor is:

- the preamble tags, at the start of the lines of the preamble and of the `%package` sections. It proposes the next free
  `SourceN:` and `PatchN:`, and marks rpm's deprecated tags;
- the keywords of the sections, scriptlets, conditionals and macro definitions, after a `%` at the start of a line, and
  the directives of `%files` in it;
- the macro names after `%` and `%{`, those of the spec and those of rpm;
- the architectures after `%ifarch`, `%ifnarch` and `%elifarch`, and in the `BuildArch`, `ExclusiveArch` and
  `ExcludeArch` tags, with rpm's macros that list them, like `%{ix86}`;
- the package names in the dependency tags but `Provides`. The packages the workspace builds come first, then those of
  the repositories, with the provides that specs require, like `pkgconfig(glib-2.0)` or `perl(Foo)`;
- the options of the parametric macros after a `-`, like the `-p` of `%autosetup -p1`, from the macro's definition in
  the spec or in rpm's macro files. rpm's manual describes those of `%setup`, `%patch` and `%autosetup`.

As you type the arguments of a parametric macro, its signature shows its options, and the one you type.

It completes nothing in the comments and the changelog.

### Hover and inlay hints

Hover shows:

- the linter's explanation of the findings on the line (`--explain`);
- the patches that a `Patch` tag, a `%patch` line or `%{PATCHn}` names: their subject, author and date, and the lines
  they change in each file, like git's diffstat;
- rpm's manual (`spec.md`) for the tags, sections, scriptlets, conditionals and `%files` directives;
- the value of a macro, when the spec's simple macros resolve it, then its definition. The definition comes from the
  spec, its tag, or rpm's macro files, with the file it is in;
- in a container, what rpm expands a macro to, at its place in the spec: specls runs `rpmspec -P` on the buffer, with
  the macro echoed before its line. This runs the shell and Lua code of the spec, and gives the values that the simple
  macros can't, like those of `%{buildroot}` or `%configure`. rpm expands nothing in the branches that the build skips,
  and the hover says so. Out of a container, the macros of the host may not be those of the distribution of the spec,
  so the hover advises `--container` instead, when the spec's simple macros don't resolve the macro;
- the version and summary of a dependency that the workspace doesn't build, or of the package that provides it, like
  `pkgconfig(glib-2.0)`.

The inlay hints show the values of the spec's simple macros where they are used, like `%{version} = 1.2`. specls
resolves them from the one-line definitions and the tags of the spec, without running its code.

### Navigation and rename

- **Go to definition** on a macro leads to its definition in the spec or in rpm's macro files. On the macros that rpm
  defines from tags, like `%{version}`, `%{SOURCE1}` or `%{S:1}`, it leads to their tags.
  On a build option, like the `x` of `%{with x}`, or on the `%{with_x}` it defines, it leads to its `%bcond` line.
- **rpm's macro files**, like `/usr/lib/rpm/macros` or `macros.d/macros.*`, have go to definition and hover on their
  macros, to follow a definition from file to file, an outline of the macros they define, and semantic tokens. specls
  tells them by their name, `macros`, `macros.*` or `.rpmmacros`, and lints only the specs.
- **References and highlights** find every way a macro is written: `%name`, `%{name}`, `%{?name}`, `%{!?name:…}`, and in
  conditions.
- **Rename** works on the macros the spec defines.
- **Subpackage rename** renames a `%package` with its `%description`, `%files`, scriptlets and triggers, in their short
  form or with `-n`. It also renames the dependencies of the spec on it, and keeps their macros, like `%{name}-libs`.
- **Packages**: go to definition on a dependency, like `BuildRequires: foo-devel`, leads to the spec that builds it: its
  `Name`, a `%package`, or a `Provides`. References of a package name list the specs that depend on it. specls
  substitutes their simple macros, like `%{name}-libs`.
- **Workspace symbols**, like Helix's `space-S`, list the sections, macro definitions and packages of all the specs of
  the workspace.

### Code actions

specls fixes these findings of the linter, and the same findings of specls without rpmlint, on their line:

| Finding | Fix |
| --- | --- |
| `macro-in-%changelog`, `macro-in-comment` | Escape the macro, as `%%foo`. |
| `setup-not-quiet` | Add `-q` to `%setup`. |
| `patch-macro-old-format` | Write `%patch0` as `%patch -P 0`. |
| `deprecated-grep` | Replace `egrep` and `fgrep` with `grep -E` and `grep -F`. |
| `buildprereq-use` | Replace `BuildPrereq` with `BuildRequires`. |
| `non-break-space` | Replace the non-breaking spaces with spaces. |

Other actions:

- **Suppress a finding**: specls adds an `addFilter` to the rpmlintrc that the linter loads for the spec, and creates it
  when there is none. specls writes the file itself, rather than leave it in a buffer to save, and lints the open specs
  again.
- **Declare the patches**: specls adds the patch files that the spec doesn't declare, with the next numbers, after the
  last `Patch` tag. After a `Patch` tag, completion proposes the patch files that the spec doesn't name yet.
- **Remove an unused macro**: specls removes the lines of a definition that `unused-macro` reports.
- **Remove a duplicate**: specls removes the line of a duplicate dependency or file, when the line holds nothing else.
- **Add a changelog entry** at the top of `%changelog`, with today's date and rpm's `%packager`, or else git's user. The
  entry has the spec's `[epoch:]version-release` when its simple macros resolve it. specls adds none with
  `%autochangelog`.
- **Bump the release**, with a changelog entry for the new release. The last number of `Release` outside macros
  increments, like the `3` of `%{?xsrel}.3%{?dist}`. When the `Version` isn't the one of the latest changelog entry,
  the action is **Update to the version** instead: `Release` becomes `1`, followed by the macros it ends with, and the
  entry says "Update to" the version. specls bumps nothing with `%autorelease`. For the tools that
  bump the release their way, `--no-bump` hides the action.
- **Show the spec as rpm sees it**: specls writes the output of `rpmspec -P`, with the macros expanded and the
  conditionals resolved, to a read-only file in `--macro-cache`, and the editor opens it. This needs a container, like
  the hover of what rpm expands a macro to.

### Highlighting and structure

- **Inactive code** is faded, like rust-analyzer does: the branches of an `%if`, `%ifarch` or `%ifos` whose condition
  is false, and those after a branch that is taken. specls evaluates the conditions like rpm, with the macros of the
  spec, those of the system it runs in, and the defaults of `%bcond`. In a container of the target distribution, the
  branches are those of that distribution. specls fades only the branches it is sure of: a macro defined with code, or
  in a branch it can't evaluate, leaves the conditions using it alone. The hover tells why the code is inactive.
- **Semantic tokens** highlight the spec with the `highlights.scm` of the grammar, the one of Neovim and Helix, for the
  editors that color with the server, like VS Code. The editor's grammar highlights the shell code of the scriptlets.
- **Outline** lists the sections, with the macros each defines, including those in conditionals.
- **Folding** works on the sections, conditionals, changelog entries, multi-line macro definitions and comment blocks.
- **Selection range** expands the selection along the syntax tree: from a name to its dependency, its tag, its section,
  and the whole spec, like VS Code's "Expand Selection".
- **Links** lead from the `Source` and `Patch` tags, and from the entries of `%sourcelist` and `%patchlist`, to the
  local file, beside the spec or in `../SOURCES`, else to their URL. `URL`, `BugURL` and `VCS` link to the web. specls
  substitutes their simple macros, the one-line `%define` and `%global` values, and the tags rpm makes macros of, like
  `%{name}` and `%{version}`. A target with another macro gets no link.

## Options

```
specls [--macro-cache DIR] [--spec-doc FILE] [--linter rpmlint|rpmcrab|none]
       [--rpmlint-config PATH]... [--rpmlintrc-dir DIR] [--packages FILE] [--no-bump]
       [--no-shellcheck] [--no-checks] [--ignore CODE]... [--container IMAGE] [--version]
```

- `--macro-cache DIR`: copy the macro files that go to definition points at to `DIR`, at their full path. When specls
  runs in a container, `DIR` is a directory shared with the host at the same path, for the editor to open them.
- `--spec-doc FILE`: rpm's manual, `spec.md`, when it is not installed, as in containers installed without
  documentation.
- `--linter rpmlint|rpmcrab|none`: the linter, rpmlint by default. With `none`, no linter runs, and specls reports
  rpm's parse warnings itself.
- `--rpmlint-config PATH`: a configuration file of the linter, or a directory of them (`-c`).
- `--rpmlintrc-dir DIR`: a directory of the filters of each package, `<package>.rpmlintrc`. The package is named after
  the directory of its spec. specls loads these filters after the rpmlintrc files beside the spec, and writes the
  suppressed findings there.
- `--packages FILE`: the packages of the repositories, for completion, hover and `package-not-found`. specls reads the
  file again when it changes. Its format is the output of `dnf repoquery` with this query format, written with real
  tabs, as dnf5 doesn't read `\t`: `%{name}<tab>%{evr}<tab>%{summary}<tab>%{provides}\n`. By default, specls runs that
  query on the cache of dnf, or else of yum, once, without refreshing it: the packages are then those of the
  repositories of the system specls runs in, as of the last run of its package manager.
- `--no-bump`: offer no action bumping the release, for the tools that bump it their way.
- `--no-shellcheck`: don't check the shell scripts of the specs with shellcheck. specls checks them by default, when
  shellcheck is installed. See [Diagnostics](#diagnostics).
- `--no-checks`: don't report the findings of specls's own checks, like `undefined-macro` or rpm's parse warnings. The
  syntax errors and the inactive branches of the conditionals are still shown.
- `--ignore CODE`: don't report the findings of code `CODE`, whatever their source: a check of specls, of the linter,
  or of shellcheck, like `unused-macro` or `SC2086`. It can be repeated. In VS Code, `specls.ignore` in the settings
  of a workspace does it for one project.
- `--container IMAGE`: run specls in a container of `IMAGE`, an image of the distribution of the specs. See
  [In containers](#in-containers).
- `--version`: print the version of specls and exit.

`--stdio` is accepted and ignored: stdio is the only transport.

## In containers

specls works on the system it runs in: it uses the macros of rpm, its macro path, the linter and its configuration. To
work on the specs of another distribution, `--container IMAGE` runs specls in a container of `IMAGE`, an image of that
distribution:

```sh
specls --container registry.fedoraproject.org/fedora:45
```

A container also keeps the code of the specs that rpm runs away from the rest of your system, and from the network. It
doesn't protect the workspace, as below. specls uses podman, or docker when podman is not installed.

At its first run, specls builds an image from `IMAGE`, with the package manager of `IMAGE`: dnf, yum or zypper. It
installs rpmlint, rpm-build and rpm's manual, when `IMAGE` lacks them, and fills the cache of the repositories, for the
completion of the package names and `package-not-found`. It also installs the packages named `*-rpm-macros` or
`*-srpm-macros`, like `python3-rpm-macros`, for the macros of the build dependencies, like `%py3_build`. specls installs
them without their dependencies, which may be whole toolchains, like golang or R: only their macro files matter. This
takes about a minute. specls answers the editor at once, so the editor doesn't give up, and serves the specs once the
image is ready. Run in a terminal, the command only builds the image. specls builds the image again when `IMAGE`
changes, like after a `podman pull`, and then removes the previous one.

The container runs with your rights on the files, and without network. specls mounts in it, at the same path as on the
host:

- the root of the workspace, where the editor starts specls;
- the files and directories of its options, like `--rpmlint-config`;
- the directory of `--macro-cache`, so go to definition opens the macro files of the container. By default, it is a
  directory of `~/.cache/specls` named after the derived image, as each image has its own macro files;
- its own binary, which must be static, like those of the releases and of the VS Code extension.

The container can write in these directories but the last one: specls writes the filters of the suppressed findings
beside the specs, or in `--rpmlintrc-dir`, and the macro files in `--macro-cache`. The code of a spec that rpm runs can
therefore change the files of the workspace, like the other specs, or those of the options. It runs as rpmlint parses
the spec, and, whatever the linter, as `rpmspec -P` shows what rpm expands a macro to. The container is meant to
reproduce the system of a distribution, and to protect the host from the specs, not the project. For specs you don't
trust, use rpmcrab outside a container, where rpm doesn't run their code.

There are some limits:

- When the repositories of `IMAGE` don't have rpmlint, like those of XCP-ng 8.3, specls runs without linter, unless
  `IMAGE` has it.
- The packages of the repositories come from dnf or yum: with zypper, there are none.
- When `IMAGE` doesn't have rpm's manual, `--spec-doc` gives it from the host.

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

## Building

```sh
cargo build --release
```

The tree-sitter-rpmspec parser is in `grammar/`. It is generated from
[a fork](https://gitlab.com/gleh/tree-sitter-rpmspec/-/tree/rpmls) that has the fixes of the grammar specls relies on.

To build a static binary, which runs in containers of any distribution:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl
```

`dist/specls.spec` builds the RPM package of Fedora and openSUSE, without network. It takes the sources of a release
and the crates of `specls-VERSION-vendor.tar.xz`, which the release workflow attaches to each release. Its `Version`
must be the version of the release, like those of `Cargo.toml` and of the VS Code extension. COPR builds it with
`.copr/Makefile`, which the release workflow triggers through the webhook of the `COPR_WEBHOOK` secret. OBS builds it
with a source service, which takes the spec from `main` and downloads the sources of the release. The release workflow
runs that service with the token of the `OBS_TOKEN` secret.

`cargo xtask release VERSION` makes a release: it sets the version of the crate, of the VS Code extension and of the
spec, with a changelog entry of git's user, runs the tests, then commits, tags and pushes to `main`.

## License

specls is distributed under the [MIT license](LICENSE).
