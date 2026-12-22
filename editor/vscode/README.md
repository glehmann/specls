# specls for VS Code

Edit RPM spec files with completion, diagnostics as you type, macro values and quick fixes. Find the missing patches
before you build, jump from a dependency to the spec that builds it, or bump the release with its changelog entry in
one action.

## Features

- **Diagnostics as you type**, from [rpmlint](https://github.com/rpm-software-management/rpmlint) or
  [rpmcrab](https://github.com/plusky/rpmcrab), [shellcheck](https://www.shellcheck.net/) on the scripts, and the
  checks of specls: undefined and unused macros, patches that are missing, not declared or not applied, duplicate
  dependencies and files.
- **Completion** of tags, sections, macros, architectures, package names, and the options of macros like
  `%autosetup -p1`, with their signature as you type.
- **Macro values** as inlay hints, and their definitions on hover, even in rpm's macro files.
- **Navigation**: go to definition, references and rename for macros, subpackages and packages, across the specs of the
  workspace.
- **Patches on hover**: their subject, author, and the lines they change in each file.
- **Quick fixes** for common findings, and actions that declare patch files, remove duplicates and unused macros, add a
  changelog entry or bump the release.
- **Inactive code**: the branches of the conditionals that the build skips are faded.
- **Containers**: work on the specs of another distribution, with its macros, its linter and its repositories.

## Getting started

The extension includes the specls server for Linux, on x86_64 and arm64. On macOS and Windows, open the specs of a
Linux machine, a container or WSL with VS Code's remote development: the extension runs there.

Install the tools that specls runs where the extension runs, which is the remote machine or container in remote
development. On Fedora:

```sh
sudo dnf install rpm-build rpmlint ShellCheck
```

On openSUSE:

```sh
sudo zypper install rpm-build rpmlint ShellCheck
```

rpm-build provides `rpmspec`, and the system has `rpm` already. specls lints with rpmlint by default in a container.
Outside one, it runs no linter, unless you choose one with `specls.linter`. When a tool is missing, specls says so at
startup, and does without it.

The server starts only once you trust the workspace. Until then, in Restricted Mode, the extension only highlights the
specs.

> **Warning**: by default, specls lints the specs with rpmlint, and has rpm expand their macros on hover, only in a
> container.
>
> rpm runs the shell and Lua code of a spec as it parses it, for the linters, rpmlint and rpmcrab, and to expand its
> macros. specls lints the specs you open, and all the specs of the workspace when it starts. A container keeps that
> code away from your system, but it can write in the workspace.
>
> To accept the risk outside a container, for the specs you trust, set `specls.linter` to `rpmlint` or `rpmcrab`:
> specls then expands the macros too. `specls.expand` set to `on` alone expands them without a linter.

Open a `.spec` file to try it: hover over `%{version}` to see its value, or type `%{` to see the macros.

## Using specls

| To… | Use | Default shortcut |
| --- | --- | --- |
| Complete a tag, macro or package name | Trigger Suggest | `Ctrl+Space` |
| See a macro's value, a patch, or rpm's manual | Show or Focus Hover | `Ctrl+K Ctrl+I` |
| Go to a macro's definition, or to the spec that builds a dependency | Go to Definition | `F12` |
| Find the uses of a macro, or the specs that depend on a package | Go to References | `Shift+F12` |
| Rename a macro or a subpackage | Rename Symbol | `F2` |
| Fix or suppress a finding, remove a duplicate, declare patch files | Quick Fix… | `Ctrl+.` |
| Bump the release, or update to a new version | Refactor… | `Ctrl+Shift+R` |
| Add a changelog entry, or show the spec as rpm sees it | Source Action…, in the editor's context menu | |
| See the findings of all the specs of the workspace | Problems view | `Ctrl+Shift+M` |
| Find a section, macro or package in the workspace | Go to Symbol in Workspace | `Ctrl+T` |
| Expand the selection along the syntax of the spec | Expand Selection | `Shift+Alt+Right` |

The shortcuts are those of VS Code on Linux. The command **specls: Restart the server** starts the server again. It
also restarts when a setting of specls changes.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `specls.linter` | `auto` | The linter: `rpmlint`, `rpmcrab`, a rewrite of rpmlint, or `none`. Both linters run the code of the specs. `auto` is rpmlint in a container, and none outside one. |
| `specls.shellcheck` | on | Checks the scripts with shellcheck, when it is installed. |
| `specls.checks` | on | Reports the findings of the checks of specls. The syntax errors and the inactive branches are shown either way. |
| `specls.ignore` | `[]` | The codes of the findings not to report, whatever their source, like `unused-macro` or `SC2086`. |
| `specls.container` | | The image of a distribution, to run the server in a container of it. |
| `specls.expand` | `auto` | Has rpm expand the macros on hover, which runs the code of the spec: `auto` does it in a container, and with a linter. |
| `specls.bumpRelease` | on | Offers the actions that bump the release. Turn it off for the tools that bump it their way. |
| `specls.server.path` | | The command that runs the server. By default, the binary of the extension, else `specls` from the `PATH`. |
| `specls.server.args` | `[]` | Other [options](https://github.com/glehmann/specls#options) of the server, like `["--macro-cache", "/var/tmp/specls"]`. They come after those of the settings above, and win over them. |
| `specls.trace.server` | `off` | Logs the messages with the server in the specls output. |

The settings of a workspace, in its `.vscode/settings.json`, apply to one project. For example, to lint the trusted specs of
a project with rpmlint, and drop two findings:

```json
{
  "specls.linter": "rpmlint",
  "specls.ignore": ["unused-macro", "SC2086"]
}
```

## Working with another distribution

To work on the specs of another distribution, run the server in a container of it, with podman or docker. In the
project's `.vscode/settings.json`:

```json
{
  "specls.container": "registry.fedoraproject.org/fedora:45"
}
```

At the first start, specls builds an image from it, with rpmlint, ShellCheck, rpm's manual, the packages of macros and
the cache of its repositories. This takes about a minute. The macros, the linter and the package names are then those
of that distribution, the hover shows what rpm expands a macro to, and specls reports the dependencies that no package
of its repositories provides. The container has no network, but it can write in the workspace.

## Further documentation

- [Diagnostics](https://github.com/glehmann/specls/blob/main/docs/diagnostics.md): the checks, and when each one stays
  silent.
- [Features](https://github.com/glehmann/specls/blob/main/docs/features.md): completion, hover, navigation and code
  actions, in detail.
- [Containers](https://github.com/glehmann/specls/blob/main/docs/containers.md): the image, the mounts, and the limits.
- [specls](https://github.com/glehmann/specls): the server, and its use in other editors.
