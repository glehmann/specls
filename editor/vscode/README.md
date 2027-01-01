# specls for VS Code

specls checks RPM spec files as you type in VS Code. Spot a missing patch before you build, jump from a dependency
to the spec that provides it, or bump the release and add a changelog entry in one action.

![VS Code showing inline macro values in Source0 and the Quick Fix menu on the second gcc dependency](https://raw.githubusercontent.com/glehmann/specls/main/docs/screenshot-vscode.png)

*specls shows the package name and version inline and offers a quick fix to remove the duplicate `BuildRequires: gcc`.*

## Features

- **Catch mistakes without saving.** specls flags undefined macros, unapplied patches, duplicate dependencies and
  repeated `%files` entries. You can also use [rpmlint](https://github.com/rpm-software-management/rpmlint) or
  [rpmcrab](https://github.com/plusky/rpmcrab) for specs and [ShellCheck](https://www.shellcheck.net/) for scripts.
- **Complete your spec.** Get suggestions for tags, sections, macros, architectures and package names. Type
  `%autosetup -` to see the available options. In `%files`, start a line with `%` to see directives with examples.
- **Trace a macro.** See its value inline, hover for its definition or press `F12` to open the file that defines it.
- **Add sources and patches.** Press `Ctrl+Space` after `Source0:` or `Patch0:` to list undeclared files beside the
  spec or in `../SOURCES`. Hover over a `Patch` tag to see the subject, author and a summary of changes by file.
- **Write SPDX license expressions.** Press `Ctrl+Space` in `License:` for identifiers, operators and exceptions.
  Hover over a license for its full name and a link to the text, or press `Ctrl+.` on `GPLv2` to replace it with
  `GPL-2.0-only`.
- **Follow dependencies.** Press `Shift+F12` on a package name to find the specs that depend on it.
- **Rename a subpackage.** Update its sections and dependencies throughout the spec in one edit.
- **Apply quick fixes.** Correct typos in package and macro names, apply ShellCheck's fixes or remove lines RPM no
  longer needs, such as a `BuildRoot` tag.
- **See what the build skips.** specls fades inactive `%if` branches. Hover over one to find out why.
- **Target another distribution.** Use its macros, linter and repositories [in a container](#working-with-another-distribution).

## Getting started

The extension includes the server for Linux, macOS and Windows.

On macOS or Windows, install Podman or Docker, then set `specls.container` to
[the image of the distribution you target](#working-with-another-distribution). The container has the RPM tools that
your system lacks. If your specs are in WSL, open them with the WSL extension of VS Code instead.

specls uses `rpm` to read system macros. You can also install these optional tools: ShellCheck to check shell scripts,
rpmlint or rpmcrab for more diagnostics, and `rpmspec`, from `rpm-build`, for macro expansion. If a tool that specls
needs is missing, it tells you at startup and continues without it. When you set `specls.container`, specls installs
ShellCheck, rpmlint and `rpm-build` in the image for you.

Install the tools where the extension runs. For a remote workspace, that means the SSH host, dev container or WSL
distribution. For example, on Fedora:

```sh
sudo dnf install rpm-build rpmlint ShellCheck
```

On openSUSE:

```sh
sudo zypper install rpm-build rpmlint ShellCheck
```

The server starts only after you trust the workspace. In Restricted Mode, the extension provides syntax highlighting
only.

> **Note:** Outside a container, specls doesn't run rpmlint or expand macros on hover unless you ask it to.
>
> If you trust your specs, set `specls.linter` to `rpmlint` or `rpmcrab` to enable linting. Both choices also enable
> macro expansion on hover. To enable expansion alone, set `specls.expand` to `on`.
>
> These features are opt-in because RPM runs a spec's shell and Lua code when it parses it, and specls checks all the
> specs in the workspace, not only the open ones. In a container, that code can still modify your workspace.

Open a `.spec` file and type `%{` to see the available macros. Hover over `%{version}` to see the value of the
`Version` tag. specls can read simple values like this without running RPM on the spec.

## Using specls

| To… | VS Code command | Linux shortcut |
| --- | --- | --- |
| Complete a tag, macro, package name, license or filename | Trigger Suggest | `Ctrl+Space` |
| See a macro value, patch summary or RPM help | Show or Focus Hover | `Ctrl+K Ctrl+I` |
| Jump to a macro definition or the spec that provides a dependency | Go to Definition | `F12` |
| Find uses of a macro or tag, or specs that depend on a package | Go to References | `Shift+F12` |
| Follow dependencies between specs one level at a time | Peek Call Hierarchy | `Shift+Alt+H` |
| Rename a macro or subpackage | Rename Symbol | `F2` |
| Fix or suppress a warning, remove a duplicate or declare patches | Quick Fix… | `Ctrl+.` |
| Bump the release or update to a new version | Refactor… | `Ctrl+Shift+R` |
| Add a changelog entry or show the spec as RPM sees it | Right-click in the editor and select Source Action… | |
| See diagnostics across the workspace | Problems view | `Ctrl+Shift+M` |
| Find a section, macro or package in the workspace | Go to Symbol in Workspace | `Ctrl+T` |
| Extend a selection from a name to its tag, then to its section | Expand Selection | `Shift+Alt+Right` |

The server restarts automatically when you change a specls setting. To restart it manually, run
**specls: Restart the server** from the Command Palette.

## Choosing a workspace

If you keep all your specs in one repository, open its folder in VS Code. If you have separate repositories such as
`rpms/curl/` and `rpms/openssl/`, use **File > Open Folder** to open `rpms/`.

The Problems view shows errors and warnings for both repositories, even if you only open `curl.spec`.
Place the cursor on `openssl-devel` in a `BuildRequires` line. Press `F12` to jump to `openssl.spec` or
`Shift+F12` to see which specs depend on `openssl-devel`.

To see what you may need to rebuild, place the cursor on `openssl` in `Name: openssl` and press `Shift+Alt+H`.
Incoming calls show the specs that require any package built by `openssl.spec`. Press `Shift+Alt+H` again to
switch between incoming calls and outgoing calls, which show the specs that provide its dependencies.

specls reads unopened specs from disk. If your `openssl` checkout is out of date, update it or open just `rpms/curl/`.

If you use `specls.container`, open the parent folder. In a multi-root workspace, the container can only see the
first folder.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `specls.linter` | `auto` | Choose `rpmlint`, `rpmcrab` or `none`. `auto` uses rpmlint in a container and no linter elsewhere. |
| `specls.shellcheck` | `true` | Check shell scripts with ShellCheck when installed. |
| `specls.checks` | `true` | Run built-in checks. Syntax errors, `alt-linux-only` and inactive branches stay visible even when this is off. |
| `specls.ignore` | `[]` | Hide diagnostics by code, regardless of source. |
| `specls.altLinux` | `auto` | `accept` or `reject` the syntax that only ALT Linux's RPM reads, like `%if_with`. `auto` accepts it on ALT Linux and in specs whose release starts with `alt`. |
| `specls.container` | `""` | Run the server in a container based on this image. |
| `specls.expand` | `auto` | Set RPM expansion to `on` or `off`. `auto` enables it in a container or when rpmlint or rpmcrab runs. |
| `specls.bumpRelease` | `true` | Offer release bump actions. Turn this off if another tool manages releases. |
| `specls.server.path` | `""` | Override the server command. The extension tries its bundled binary first, then `specls` on `PATH`. |
| `specls.server.args` | `[]` | Pass extra [server options](https://github.com/glehmann/specls#options) after the options set above. |
| `specls.trace.server` | `off` | Choose `messages` or `verbose` to trace server communication in the specls output channel. |

Use `.vscode/settings.json` to configure a single workspace. For example, in a trusted project, you can enable
rpmlint and hide two diagnostics, one from specls and one from ShellCheck:

```json
{
  "specls.linter": "rpmlint",
  "specls.ignore": ["unused-macro", "SC2086"]
}
```

## Working with another distribution

With Podman or Docker installed, you can run specls in your target distribution. To use Fedora 45, add this to
`.vscode/settings.json`:

```json
{
  "specls.container": "registry.fedoraproject.org/fedora:45"
}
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
See [how to enable them](https://github.com/glehmann/specls/blob/main/docs/containers.md#epel-and-crb).

The first run takes about a minute. specls builds a reusable image with Fedora's RPM macros, manual, linters and
repository cache. You can then hover over a macro to see how Fedora expands it and check whether your workspace or
Fedora's repositories provide each dependency.

The container runs without network access but can modify files in your workspace.

## Further documentation

- [Diagnostics](https://github.com/glehmann/specls/blob/main/docs/diagnostics.md): diagnostic codes, exceptions and quick fixes.
- [Features](https://github.com/glehmann/specls/blob/main/docs/features.md): completion, hover, navigation and code actions.
- [Containers](https://github.com/glehmann/specls/blob/main/docs/containers.md): image setup, file access and limits.
- [specls](https://github.com/glehmann/specls): server options and setup for other editors.
