# specls

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/specls-logo-dark.png">
    <img alt="specls — RPM spec file language server" src="docs/specls-logo-light.png" width="500">
  </picture>
</p>

A language server for RPM spec files: the findings of
[rpmlint](https://github.com/rpm-software-management/rpmlint) or [rpmcrab](https://github.com/plusky/rpmcrab) as the
spec is typed, and the editor features of a syntax tree, from
[tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec).

specls itself never asks rpm to expand the spec, which would run its shell and Lua code: what it shows of the macros
comes from their definitions. But rpmlint, the default linter, has rpm parse the specs, those of the workspace included.
For specs you don't trust, use `--linter rpmcrab`, or a container.

## Features

- **Diagnostics**: the findings of the linter, 300 ms after the last change, on the lines they are about, without saving
  the spec.
  - Those of all the specs of the workspace too, as they are on disk, for the workspace diagnostics of the editor, like
    Helix's `space-D`: up to three directories deep, but in hidden directories and `target`, linted in the background,
    after the open specs.
  - Linted again when the editor reports a change of a spec, of an rpmlintrc file, or of the configuration, even out of
    the editor, like a `git checkout`, when it watches the files, like Helix.
  - rpmlint, the default, lints a copy of the buffer, in a directory linking to the other files of the spec's, for
    `%include %{SOURCE1}`: about 0.2 s a spec. rpm parses it, running its code as it is typed: for specs you don't
    trust, run it in a container, without network nor write access to the project.
  - rpmcrab (`--linter rpmcrab`) reads the buffer from its stdin, without having rpm parse it (`--no-spec-parse`): about
    0.06 s.
  - The rpmlintrc files beside the spec, and the configuration and filters of the project, with `--rpmlint-config` and
    `--rpmlintrc-dir`.

- **Syntax errors**, as the spec is typed, at once, before the linter: an `%if` without `%endif`, an unclosed `%{`… They
  are warnings, on the first line of the error, as the parser may be wrong where rpm is not.

- **Patch checks**, of specls itself, on what the linters do not see:
  - `patch-not-found`: a `Patch` tag whose file is neither beside the spec nor in `../SOURCES`;
  - `patch-not-declared`: a `.patch` or `.diff` file of the spec's directory named neither by the spec nor by the other
    files there, like the patch lists a spec includes;
  - `patch-not-applied`: a numbered patch no `%patch`, `%{PATCHn}` or `%{P:n}` applies, unless `%autosetup` or
    `%autopatch` applies them all.

  Each is skipped when it cannot be sure, like with sources whose macros are not simple.

  A code action declares the patch files not declared, with the next numbers, after the last `Patch` tag, and the patch
  files not named yet complete after a `Patch` tag.

- **Undefined macros** (`undefined-macro`), of specls itself: the macros the spec uses that neither it, its tags,
  rpmbuild, nor rpm's macro table (`rpm --showrc`) define, like a typo in a name. The uses specls cannot be sure of are
  skipped: under a condition, like `%{?name}` or in an `%if`, in the arguments of builtins, like `%{expand:}` and
  `%{lua:}`, in the changelog, the names of three letters or fewer without braces, which may be formats rpm leaves
  alone, like `date +%Y%m%d`, and the whole spec when it defines macros in other files or with code, like `%include` or
  `rpm.define()`. The macros are those of the system specls runs in, so the macros of packages not installed, or given
  to `rpmbuild` with `--define`, are reported too.

- **Hover**:
  - the linter's explanation of the findings on the line (`--explain`);
  - rpm's manual (`spec.md`) for tags, sections, scriptlets, conditionals and `%files` directives;
  - the value of a macro, when the spec's simple macros resolve it, like the inlay hints, then its definition, from the
    spec, its tag, or rpm's macro files, with the file it is in;
  - the version and summary of a dependency the workspace does not build, or of the package providing it, like
    `pkgconfig(glib-2.0)`.

- **Inlay hints**: the values of the spec's simple macros where they are used, like `%{version} = 1.2`, when its
  one-line definitions and tags resolve them, without running its code. Helix shows them with
  `display-inlay-hints = true` in `[editor.lsp]`.

- **Semantic tokens**: the highlighting of the grammar's `highlights.scm`,
  the one of Neovim and Helix, for the editors that color with the server,
  like VS Code. The shell code of the scriptlets is left to the editor's
  grammar.
- **Outline**: the sections, with the macros each defines, including those in conditionals.

- **Workspace symbols**, like Helix's `space-S`: the sections, macro definitions and packages of all the specs of the
  workspace.

- **Folding**: sections, conditionals, changelog entries, multi-line macro definitions and comment blocks.

- **Macros**:
  - go to definition, in the spec, or in rpm's macro files, and from the macros rpm defines from tags, like
    `%{version}`, `%{SOURCE1}` or `%{S:1}`, to their tags;
  - references and highlights, of every way a macro is written: `%name`, `%{name}`, `%{?name}`, `%{!?name:…}`, and in
    conditions;
  - rename, of the macros the spec defines.

- **Subpackage rename**: a `%package` with its `%description`, `%files`, scriptlets and triggers, in their short form or
  with `-n`, and the dependencies of the spec on it, keeping their macros, like `%{name}-libs`.

- **Packages**, across the specs of the workspace:
  - go to definition on a dependency, like `BuildRequires: foo-devel`, to the spec building it: its `Name`, a
    `%package`, or a `Provides`;
  - references of a package name, built or required: the specs depending on it.

  Their simple macros are substituted, like `%{name}-libs`.

- **Completion**, only where each can be written:
  - preamble tags at the start of the lines of the preamble and `%package` sections, with the next free `SourceN:` and
    `PatchN:`, and rpm's deprecated tags marked so;
  - section, scriptlet, conditional and macro definition keywords after `%` at the start of a line, and the directives
    of `%files` in it;
  - macro names after `%` and `%{`, those of the spec and rpm's;
  - architectures after `%ifarch`, `%ifnarch` and `%elifarch`, and in the `BuildArch`, `ExclusiveArch` and `ExcludeArch`
    tags, with rpm's macros listing them, like `%{ix86}`;
  - package names in the dependency tags but `Provides`: those the workspace builds first, then those of the
    repositories, with the provides specs require, like `pkgconfig(glib-2.0)` or `perl(Foo)`;
  - nothing in comments and the changelog.

- **Links**:
  - `Source` and `Patch` tags, and the entries of `%sourcelist` and `%patchlist`, to the local file, beside the spec or
    in `../SOURCES`, else to their URL;
  - `URL`, `BugURL` and `VCS` to the web.

  Their simple macros, one-line `%define` and `%global` values and the tags rpm makes macros of, like `%{name}` and
  `%{version}`, are substituted; a target with another macro gets no link.

- **Code actions**:
  - fix a finding of the linter, on its line:
    - `macro-in-%changelog` and `macro-in-comment`: escape the macro, as `%%foo`;
    - `setup-not-quiet`: add `-q` to `%setup`;
    - `patch-macro-old-format`: write `%patch0` as `%patch -P 0`;
    - `deprecated-grep`: replace `egrep` and `fgrep` with `grep -E` and `grep -F`;
    - `buildprereq-use`: replace `BuildPrereq` with `BuildRequires`;
    - `non-break-space`: replace the non-breaking spaces with spaces;
  - suppress a finding, with an `addFilter` in the rpmlintrc the linter loads for the spec, created when there is none:
    specls writes it, rather than the editor, which would leave it in a buffer to save, and lints the open specs again;
  - add a changelog entry at the top of `%changelog`, with today's date, rpm's `%packager`, or else git's user, and the
    spec's `[epoch:]version-release` when its simple macros resolve it; none with `%autochangelog`.

## Options

```
specls [--macro-cache DIR] [--spec-doc FILE] [--linter rpmlint|rpmcrab]
       [--rpmlint-config PATH]... [--rpmlintrc-dir DIR] [--packages FILE]
```

- `--macro-cache DIR`: copy the macro files go to definition points at to `DIR`, at their full path. When specls runs in
  a container, `DIR` is a directory shared with the host at the same path, for the editor to open them.
- `--spec-doc FILE`: rpm's manual, `spec.md`, when it is not installed, as in containers installed without
  documentation.
- `--linter rpmlint|rpmcrab`: the linter, rpmlint by default.
- `--rpmlint-config PATH`: a configuration file of the linter, or a directory of them (`-c`).
- `--rpmlintrc-dir DIR`: a directory of the filters of each package, `<package>.rpmlintrc`, the package named after the
  directory of its spec, loaded after the rpmlintrc files beside the spec. The suppressed findings go there.
- `--packages FILE`: the packages of the repositories, for completion and hover, read again when the file changes. Its
  format is the output of `dnf repoquery` with this query format, written with real tabs, as dnf5 doesn't read `\t`:
  `%{name}<tab>%{evr}<tab>%{summary}<tab>%{provides}\n`. By default, specls runs that query on dnf's cache, once,
  without refreshing it: the packages are then those of the host's repositories, as of its last `dnf` run.

`--stdio` is accepted and ignored: stdio is the only transport.

## In containers

specls works on the system it runs in: rpm's macros and its macro path, the linter and its configuration. To work on the
specs of another distribution, run it in a container of it, with the specs mounted at the same path as on the host, for
the paths of the editor to be those of the container, and a `--macro-cache` directory shared likewise. With podman,
`--userns=keep-id` gives it the files of the user.

[xcraft](https://github.com/glehmann/xcraft) runs it this way: `xcraft lsp`, from the directory of the project.

## Editors

With VS Code, install the specls extension, which includes the binary for
Linux, from the Marketplace or Open VSX. It is in `editor/vscode`.

With Helix, in `languages.toml`:

```toml
[language-server.specls]
command = "specls"

[[language]]
name = "rpmspec"
language-servers = ["specls"]
```

## Installing

```sh
cargo install specls
```

Or a static binary of the [releases](https://github.com/glehmann/specls/releases).

## Building

```sh
cargo build --release
```

The tree-sitter-rpmspec parser is in `grammar/`, generated from [a
fork](https://gitlab.com/gleh/tree-sitter-rpmspec/-/tree/rpmls) with the fixes of its grammar specls relies on.

A static binary, to run in containers of any distribution:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl
```

At run time, specls needs `rpm`, for the macro files, and the linter: `rpmlint`, or `rpmcrab` with `--linter rpmcrab`.
