# Diagnostics

specls reports what the linter, shellcheck and its own checks find in the specs. This page tells how each of them
works, and when a check reports nothing. The [README](../README.md#diagnostics) gives the overview.

## When specls lints

specls checks the spec 150 ms after its last change. Its own findings appear first, then those of the linter and of
shellcheck, which are slower. Until they end, their previous findings stay.

- specls lints the buffer, not the file on disk, so you don't need to save the spec.
- specls also lints all the specs of the workspace, as they are on disk, for the workspace diagnostics of the editor,
  like Helix's `space-D`. It lints them in the background, after the open specs. It looks for them up to three
  directories deep, but not in hidden directories, nor in `target`, `BUILD` and `BUILDROOT`, where builds unpack the
  sources.
- specls lints the specs again when the editor reports a change of a spec, of an rpmlintrc file or of the
  configuration. This includes changes made outside the editor, like a `git checkout`, when the editor watches the
  files, like Helix does.
- When a package of the workspace is renamed, or its version changes, specls checks the specs that require it again,
  the closed ones too.
- When the packages that a spec builds change, specls checks the other open specs again, as they may require them.

## The linters

specls lints with rpmlint by default in a container, and runs no linter outside one. `--linter rpmlint` and
`--linter rpmcrab`, a rewrite of rpmlint, choose the linter. specls copies the buffer in a directory that links to the
other files of the spec's directory, for `%include %{SOURCE1}`, and the linter lints the copy. Both linters have rpm
parse the spec, which runs its shell and Lua code, in about 0.2 s.

The linter loads the rpmlintrc files beside the spec. `--rpmlint-config` and `--rpmlintrc-dir` add the configuration and
the filters of the project.

Before 2.9, rpmlint loads only one rpmlintrc file, so specls gives it the `addFilter` and `setBadness` lines of all of
them in one file.

With rpmlint 1, as in Mageia, Amazon Linux or EL9, specls passes only the `addFilter` lines. These filters replace the
configuration of the user, `~/.config/rpmlint`. rpmlint 1 can't read the files of `--rpmlint-config`, which are for
rpmlint 2, so specls ignores them.

When the linter fails, specls shows its first error in the editor, and logs the others.

With `--linter none`, no linter runs. At startup, specls tells the editor which of the tools it runs it doesn't find,
and runs neither a missing linter, as with `--linter none`, nor a missing shellcheck.

## shellcheck

[shellcheck](https://www.shellcheck.net/) checks the shell scripts of the spec: its build sections, like `%build`, and
its scriptlets, but not those whose `-p` names another interpreter, like `-p <lua>`. shellcheck doesn't know rpm's
syntax, so specls changes the scripts first:

- the macros, and the variables that rpm sets, like `$RPM_BUILD_ROOT`, become words of their length. Like rpm, specls
  leaves alone the macros that nothing defines, like the `%s` of `printf '%s'`;
- the lines of the conditionals and of the macro definitions become empty, and so do the branches that the build skips.

The findings are therefore on the lines of the spec. specls turns off those that the replaced macros make up, like the
comparisons of constants. In the build sections, it also turns off SC2164, the `cd` without `|| exit`, as rpm runs them
with `sh -e`.

shellcheck reads the configuration of the user, like `~/.shellcheckrc` or `SHELLCHECK_OPTS="-e SC2086"`, but not the
one of the project, as it checks copies of the scripts. When shellcheck is not installed, specls says so at startup, and
checks no scripts. `--no-shellcheck` turns the check off.

In a container, specls installs the ShellCheck of the distribution in the image. When the distribution has none, or
one too old, like XCP-ng 8.3, specls downloads the static binary of a shellcheck release from GitHub instead, on x86_64
and aarch64.

## The checks of specls

specls adds checks of its own, on what the linters don't see:

| Check | What it reports |
| --- | --- |
| Syntax errors | An `%if` without `%endif`, an unclosed `%{`, an option without its argument, like `%patch -P`, text after `%else` or `%endif`, which rpm rejects since its version 4.20, a line without a tag in the preamble, but not under `%if 0`, which packagers use for comments… They appear at once, before the linter, but on the line you type, only with its findings. They are warnings, on the first line of the error, because the parser may be wrong where rpm is not. When rpm reports an error on the same line, only the error of rpm appears. |
| `alt-linux-only` | The syntax that only the rpm of ALT Linux reads, like `%if_with x`, `%ifdef x` and `BuildRequires(pre):`. specls accepts it on ALT Linux, and in the specs whose release starts with `alt`, like `alt1`, in the tag or the changelog. `--alt-linux` [changes it](#choosing-what-specls-reports). |
| `patch-not-found` | A `Patch` tag whose file is neither beside the spec nor in `../SOURCES`. |
| `source-not-found` | A `Source` tag whose file is neither beside the spec, nor in `../SOURCES`, nor in the list of the sources kept elsewhere: `sources`, as in Fedora, or `../SOURCES/sha1.lst`, as in Mageia. |
| `patch-not-declared` | A `.patch` or `.diff` file of the spec's directory that neither the spec nor the other files there name. Those files include the patch lists a spec includes. |
| `patch-not-applied` | A numbered patch that no `%patch`, `%{PATCHn}` or `%{P:n}` applies, unless `%autosetup` or `%autopatch` applies them all. |
| `duplicate-number` | A `Patch` or a `Source` whose number another one already has, like a second `Patch42`. rpm rejects the spec, but doesn't tell the line. It is an error. |
| `no-description-tag` | A `%description` without text. rpmlint has the same check, but only for the built packages. A comment is no text, as rpm drops it. |
| `undefined-macro` | A macro that neither the spec, its tags, rpmbuild nor rpm's macro table (`rpm --showrc`) define, like a typo in a name. |
| `unused-macro` | A `%global` or `%define` that nothing uses. specls fades it, and a code action removes it. |
| `unneeded-buildroot` | A `BuildRoot` tag: rpm ignores it, and sets `%{buildroot}` itself. specls fades it, and a code action removes it, like the next two. |
| `unneeded-buildroot-cleaning` | An `rm -rf %{buildroot}` that starts `%install`: rpm empties the directory before. |
| `unneeded-defattr` | A `%defattr(-,root,root)` or `%defattr(-,root,root,-)`, which sets the attributes that are the default ones. |
| `duplicate-dependency` | A dependency that a tag of the same kind already gives, with the same version, which rpm merges silently. The `BuildRequires` of the subpackages are those of the whole build. |
| `file-listed-twice` | A file that the same `%files` already lists, by its path, by a directory that holds it, or by a glob. rpmbuild warns about it at the end of the build. |
| `duplicate-locale` | A locale that a `%lang` repeats, which rpmbuild warns about too. |
| `package-not-found` | A dependency that neither the specs of the workspace nor the packages of the repositories provide, like a typo in a name, or a package of another distribution. |
| `version-not-available` | A dependency on a version, like `cmake >= 4`, that the workspace and the repositories only provide in other versions. The message gives those versions. |

### What the checks skip

The checks of the patches and sources skip what they can't be sure of, like sources whose macros are not simple, and the
URLs. `source-not-found` needs a list of the sources kept elsewhere: without one, a missing file may just be stored
there. It also skips a spec that another spec beside it names, because its sources may only exist during the build of the
other one.

`duplicate-number` skips the branches of a conditional that exclude each other, or that the build skips.

`undefined-macro` skips the uses it can't be sure of:

- the uses under a condition, like `%{?name}` or in an `%if`;
- the uses in the arguments of builtins, like `%{expand:}` and `%{lua:}`;
- the uses in the changelog;
- the names of three letters or fewer without braces, as they may be formats that rpm leaves alone, like
  `date +%Y%m%d`;
- the whole spec when it defines macros in other files or with code, like with `%include` or `rpm.define()`.

`unused-macro` skips the macros that rpm may read: those that rpm defines, those that its macros or its Lua modules
name, like `%{forgeurl}` for `%forgemeta`, and those that start with `_`, like `%{_lto_cflags}`. It skips the whole spec
when it has undefined macros, as their package may read the macros of the spec, and when it defines macros in other
files or with code. Only rpm reads the macros: a tool that reads the spec itself may still use them.

`unneeded-buildroot-cleaning` skips the scripts that then create the directory themselves, like with
`mkdir %{buildroot}`. `unneeded-defattr` skips a `%defattr` that goes back to the default attributes after another one.

The duplicates in the branches of a conditional that exclude each other, like `%if` and `%else`, are not duplicates.
`file-listed-twice` expands the paths with the simple macros of the spec and those of rpm, and skips the paths with
other macros. It skips `%exclude`, which is meant to repeat a path. It also skips the `%files` sections that hold the
header of another in a conditional, as their lines may belong to either package. Its paths are those of the system
specls runs in, like the macros: on Fedora 42 and later, `%{_sbindir}` is `/usr/bin`, so `%{_sbindir}/foo` and
`%{_bindir}/foo` are the same file there, but not on the distributions before.

### The macros and packages of the system

The macros are those of the system specls runs in. specls therefore reports as undefined the macros of the packages that
are not installed, and those given to `rpmbuild` with `--define`. When a package of the repositories defines the macro,
like `python3-rpm-macros` defines `%py3_build`, the warning becomes a hint that names the package. specls knows these
packages from their `rpm_macro()` provides, which the packages of Fedora, EL10 and openSUSE declare, but not those of
EL9 or older. Like `package-not-found`, this needs a container or `--packages`, and with openSUSE, only `--packages`
gives the packages.

`package-not-found` and `version-not-available` run only when the packages are those of the distribution of the specs:
in a container, or with `--packages`. The repositories of the host may be those of another distribution.

A missing package or version is an error, because the build or the installation fails without it. It is only a warning
in `Recommends`, `Suggests`, `Supplements`, `Enhances` and `OrderWithRequires`, because rpm ignores them when no
package provides them.

The checks skip:

- the names that the repositories don't list, like files, or that specs don't require by hand, like libraries;
- the names with macros that are not simple;
- the dependencies in the branches of conditionals that the build skips;
- the whole spec when there are no packages, like in a container without the cache of its package manager.

`version-not-available` compares the versions like rpm: a version without a release matches all its releases, a missing
epoch is 0, and a provide without a version satisfies all the dependencies. One of the versions of the workspace or of
the repositories is enough, so you can raise a version in a spec and in those that require it at the same time. The
check also skips:

- the versions that specls can't resolve, like those with a macro that the spec defines twice or in an `%if`. When only
  the release is unknown, as with `%{?dist}`, specls compares the rest of the version;
- the subpackages of the spec that it doesn't declare with `%package`, like `ghc-base-devel` in `ghc.spec`, because a
  macro may build them;
- the rich dependencies, like `(foo >= 2 if bar)`.

## rpm's parse warnings

The linter has rpm parse the spec, and reports rpm's warnings as `specfile-warning`. When no linter runs, because of
`--linter none`, or because the linter isn't installed or fails, specls reports these warnings itself. It reads them from the
spec's text, without running its code:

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

## Checking specs without an editor

`specls check [OPTIONS] [PATH]...` prints the findings of the specs, for a CI. It takes the same options as the server,
`--container` included, and ignores those that only matter in an editor, like `--no-bump`.

A `PATH` is a spec, or a directory whose specs are looked for like those of a workspace, up to three directories deep.
By default, it is the current directory. Start the command at the root of the repository even to check a single spec:
the dependencies are also looked for in the specs of the current directory, as when an editor starts there.

Each finding is on its own line, as `path:line:column: severity: message`, where the severity is `error`, `warning`,
`info` or `hint`. The message starts with the code that `--ignore` takes. The branches that the build skips are no
findings. The summary, and the tools that specls doesn't find, go to the standard error.

With `--format rdjsonl`, each line is a finding in the
[JSON format of reviewdog](https://github.com/reviewdog/reviewdog/tree/master/proto/rdf), which
[comments pull requests](../README.md#checking-specs-in-ci) with it. Its columns are in bytes, and the hints become
`INFO`.

| Exit code | Meaning |
| --- | --- |
| 0 | The specs have no error, and with `--strict`, no warning either. |
| 1 | A spec has an error, or with `--strict`, a warning. |
| 2 | specls couldn't check the specs: a wrong option, no spec to check, or a linter that fails. |

A tool that isn't installed doesn't fail the command: specls does without it, and says so. As in an editor, specls runs
rpmlint by default only in a container, and checks the dependencies only in a container or with `--packages`.

specls checks the sources of the specs only. To check the packages you build, run rpmlint on them.

## Choosing what specls reports

- `--linter none` runs no linter.
- `--no-shellcheck` checks no scripts.
- `--no-checks` turns off the checks of specls, rpm's parse warnings included. The syntax errors, `alt-linux-only` and the
  inactive branches of the conditionals are still shown.
- `--alt-linux accept` never reports the syntax of ALT Linux, and `--alt-linux reject` always does, even in its specs,
  like to share a spec with another distribution.
- `--ignore CODE` drops the findings of a code, whatever their source: a check of specls, of the linter, or of
  shellcheck, like `unused-macro` or `SC2086`. It can be repeated.
- A filter in an rpmlintrc file hides a finding of the linter. The code action **Suppress** writes it for you, see
  [Code actions](features.md#code-actions).

In VS Code, the settings `specls.linter`, `specls.shellcheck`, `specls.checks`, `specls.altLinux` and `specls.ignore` set
these options. In the settings of a workspace, they apply to one project.
