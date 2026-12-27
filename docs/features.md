# Features

This page tells what each feature of specls does, and where it stops. The [README](../README.md) gives the overview,
and [Diagnostics](diagnostics.md) the checks.

## Completion

specls completes only what can be written where the cursor is:

- the preamble tags, at the start of the lines of the preamble and of the `%package` sections. It proposes the next free
  `SourceN:` and `PatchN:`, and marks rpm's deprecated tags;
- the keywords of the sections, scriptlets, conditionals and macro definitions, after a `%` at the start of a line, and
  the directives of `%files` in it, with an example of each;
- the macro names after `%` and `%{`, those of the spec and those of rpm;
- the architectures after `%ifarch`, `%ifnarch` and `%elifarch`, and in the `BuildArch`, `ExclusiveArch` and
  `ExcludeArch` tags, with rpm's macros that list them, like `%{ix86}`;
- the package names in the dependency tags but `Provides`. The packages the workspace builds come first, then those of
  the repositories, with the provides that specs require, like `pkgconfig(glib-2.0)` or `perl(Foo)`;
- the SPDX identifiers in the `License` tags, with the full name of each license, then `AND`, `OR` and `WITH`, and the
  exceptions after `WITH`;
- the options of the parametric macros after a `-`, like the `-p` of `%autosetup -p1`, from the macro's definition in
  the spec or in rpm's macro files. rpm's manual describes those of `%setup`, `%patch` and `%autosetup`;
- the files beside the spec, or in `../SOURCES`, that it doesn't name yet: the patches after a `Patch` tag, and the
  others after a `Source` tag.

As you type the arguments of a parametric macro, its signature shows its options, and the one you type.

specls completes nothing in the comments and the changelog.

## Hover and inlay hints

Hover shows:

- the linter's explanation of the findings on the line (`--explain`);
- the patches that a `Patch` tag, a `%patch` line or `%{PATCHn}` names: their subject, author and date, and the lines
  they change in each file, like git's diffstat;
- rpm's manual (`spec.md`) for the tags, sections, conditionals and `%files` directives. When it is not installed,
  [specls downloads it](../README.md#rpms-manual);
- built-in descriptions and examples for keywords the manual skips or only lists. These include `%global`, `%define`,
  `%undefine`, `%autosetup`, `%autopatch`, `%files`, `%changelog`, scriptlets like `%post`, triggers and the `%files`
  directives `%exclude`, `%lang` and `%docdir`;
- the license under the cursor in a `License` tag: its full name, whether it is permissive or copyleft, whether the OSI
  and the FSF approve it, and a link to its text. For an old name like `GPLv2` or `BSD`, the hover gives the SPDX
  identifiers it stands for, and for a vague one like `LGPL`, those it may mean. The categories come from
  [ScanCode LicenseDB](https://scancode-licensedb.aboutcode.org/), under
  [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/). They are no legal advice;
- the value of a macro, when the spec's simple macros resolve it, then its definition. The definition comes from the
  spec, its tag, or rpm's macro files, with the file it is in;
- what rpm expands a macro to, at its place in the spec. specls runs `rpmspec -P` on the buffer, with the macro echoed
  before its line. This runs the shell and Lua code of the spec, and gives the values that the simple macros can't,
  like those of `%{buildroot}` or `%configure`. rpm expands nothing in the branches that the build skips, and the hover
  says so. specls does it by default in a container, and with a linter, which has rpm run the code of the specs already.
  `--expand` and `--no-expand` choose. Outside a container, the hover says that it shows the expansion of the rpm of
  this system, which may not be the one of the distribution of the spec. When specls doesn't expand the macros by
  default, the hover tells how to, if the spec's simple macros don't resolve the macro;
- the version and summary of a dependency, or of the package that provides it, like `pkgconfig(glib-2.0)`. For the
  packages the workspace builds, they come from the tags of their spec, which the hover names, as in the editor when it
  is open. Only the spec's simple macros are resolved: the release comes without its `%{?dist}`, and a version or a
  release using another macro is left out.

The inlay hints show the values of the spec's simple macros where they are used, like `%{version} = 1.2`. specls
resolves them from the one-line definitions and the tags of the spec, without running its code.

## Navigation and rename

- **Go to definition** on a macro leads to its definition in the spec or in rpm's macro files. On the macros that rpm
  defines from tags, like `%{version}`, `%{SOURCE1}` or `%{S:1}`, and on the number of `%patch -P 1`, it leads to their
  tags. On a build option, like the `x` of `%{with x}`, or on the `%{with_x}` it defines, it leads to its `%bcond` line.
- **rpm's macro files**, like `/usr/lib/rpm/macros` or `macros.d/macros.*`, have go to definition and hover on their
  macros, to follow a definition from file to file, an outline of the macros they define, and semantic tokens. specls
  recognizes them by their name, `macros`, `macros.*` or `.rpmmacros`, and lints only the specs.
- **References and highlights** find every way a macro is written: `%name`, `%{name}`, `%{?name}`, `%{!?name:…}`, and in
  conditions. On a tag, like `Release:`, they find the uses of its macro, `%{release}`. On `Source1:` and `Patch1:`,
  they also find `%{S:1}`, `%setup -a 1` and `%patch -P 1`.
- **Rename** works on the macros the spec defines.
- **Subpackage rename** renames a `%package` with its `%description`, `%files`, scriptlets and triggers, in their short
  form or with `-n`. It also renames the dependencies of the spec on it, and keeps their macros, like `%{name}-libs`.
- **Packages**: go to definition on a dependency, like `BuildRequires: foo-devel`, leads to the spec that builds it: its
  `Name`, a `%package`, or a `Provides`. The references of a package name list the specs that depend on it. specls
  substitutes their simple macros, like `%{name}-libs`.
- **Call hierarchy** shows the dependencies between the specs of the workspace, level by level: the callers of a spec
  are those that require its packages, and it calls those that build what it requires. On the name of a subpackage,
  the callers are only those that require it. Use it to find what to rebuild after a change.
- **Workspace symbols**, like Helix's `space-S`, list the sections, macro definitions and packages of all the specs of
  the workspace.

## Code actions

specls offers quick fixes for these findings, those of the linter and the same ones of specls without rpmlint. A fix
changes only the line of the finding, when the line still holds what it is about:

| Finding | Fix |
| --- | --- |
| `macro-in-%changelog`, `macro-in-comment` | Escape the macro, as `%%foo`. |
| `setup-not-quiet` | Add `-q` to `%setup`. |
| `patch-macro-old-format` | Write `%patch0` as `%patch -P 0`. |
| `deprecated-grep` | Replace `egrep` and `fgrep` with `grep -E` and `grep -F`. |
| `buildprereq-use` | Replace `BuildPrereq` with `BuildRequires`. |
| `non-break-space` | Replace the non-breaking spaces with spaces. |

Other actions:

- **Apply all the safe fixes**: specls applies at once the fixes of the table above, and removes the duplicates and the
  lines that rpm no longer needs. The other findings leave you a choice, like the similar names of a typo, an unused
  macro or ShellCheck's fixes, and stay one by one. In VS Code, run "Fix All" from the command palette. To have it done
  when you save, add this to your settings:

  ```json
  "[rpmspec]": { "editor.codeActionsOnSave": { "source.fixAll": "explicit" } }
  ```

- **Fix a typo**: for `package-not-found` and `undefined-macro`, specls offers up to three similar names, like
  `openssl-devel` for `opensl-devel`. The packages are those of the workspace and of the repositories, and the macros
  those of the spec and of rpm.
- **Apply ShellCheck's fix**: for its findings that have one, like the quotes around `$dir`. specls offers none that
  would replace a macro, which ShellCheck doesn't see.
- **Suppress a finding**: specls adds an `addFilter` to the rpmlintrc that the linter loads for the spec, and creates it
  when there is none. specls writes the file itself, rather than leave it in a buffer to save, and lints the open specs
  again.
- **Replace an old license name**: with the cursor on `GPLv2` in a `License` tag, specls writes `GPL-2.0-only`. For a
  name that may mean several licenses, like `LGPL` or `BSD`, it offers each of them.
- **Sort the dependencies**: with the cursor on a `BuildRequires`, a `Requires` or another dependency, specls sorts the
  lines of the same tag around it by their name. It moves whole lines, and leaves them as they are written. The lines to
  sort end at a comment, an empty line, a conditional or another tag.
- **Declare the patches**: specls adds the patch files that the spec doesn't declare, with the next numbers, after the
  last `Patch` tag.
- **Remove an unused macro**: specls removes the lines of a definition that `unused-macro` reports.
- **Remove a duplicate**: specls removes the line of a duplicate dependency or file, when the line holds nothing else.
- **Remove an unneeded line**: specls removes a `BuildRoot` tag, the `rm -rf %{buildroot}` that starts `%install`, or a
  `%defattr` with the default attributes.
  specls offers these removals only with the findings of the current text: they come back once the lint of a change
  ends.
- **Add a changelog entry** at the top of `%changelog`, with today's date and rpm's `%packager`, or else git's user. The
  entry has the spec's `[epoch:]version-release` when its simple macros resolve it. specls adds none with
  `%autochangelog`.
- **Bump the release**, with a changelog entry for the new release. The last number of `Release` outside macros
  increments, like the `3` of `%{?xsrel}.3%{?dist}`. When the `Version` isn't the one of the latest changelog entry,
  the action is **Update to the version** instead: `Release` becomes `1`, followed by the macros it ends with, and the
  entry says "Update to" the version. specls bumps nothing with `%autorelease`. For the tools that bump the release
  their way, `--no-bump` hides the action.
- **Show the spec as rpm sees it**: specls writes the output of `rpmspec -P`, with the macros expanded and the
  conditionals resolved, to a read-only file, and the editor opens it. The file is in `--macro-cache`, or else in
  `~/.cache/specls` outside a container. Like the hover of what rpm expands a macro to, this needs the expansion of
  the macros.

## Highlighting and structure

- **Inactive code** is faded: the branches of an `%if`, `%ifarch` or `%ifos` whose condition is false, and those after
  a branch that is taken. specls evaluates the conditions like rpm, with the macros of the spec, those of the system it
  runs in, and the defaults of `%bcond`. In a container of the target distribution, the branches are those of that
  distribution. specls fades only the branches it is sure of: a macro defined with code, or in a branch it can't
  evaluate, leaves the conditions using it alone. The hover tells why the code is inactive.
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
  In the changelog and the comments, the bugs and vulnerabilities link to their page: `CVE-2024-1234`, `GHSA-…`,
  `XSA-400`, `rhbz#1234567`, `RHEL-1234`, SUSE's `bsc#`, `bnc#` and `boo#`, and Mageia's `mga#`.
