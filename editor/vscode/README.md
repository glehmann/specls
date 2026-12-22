# specls for VS Code

RPM spec files in VS Code, with [specls](https://github.com/glehmann/specls),
a language server for them:

- the findings of
  [rpmlint](https://github.com/rpm-software-management/rpmlint) or
  [rpmcrab](https://github.com/plusky/rpmcrab) as you type,
  with fixes, and specls' own checks, like undefined macros, missing
  patches, or, in a container, dependencies no package provides;
- the findings of [shellcheck](https://www.shellcheck.net/) on the scripts,
  when it is installed;
- completion of the tags, macros, architectures, package names of the
  dependencies and options of the parametric macros, like `%autosetup -p1`,
  with their signature as you type;
- go to definition, references, rename and hover for the macros, tags and
  packages, and go to definition, hover and highlighting in rpm's macro
  files too;
- the subject, author and changed files of the patches on hover;
- actions adding a changelog entry, or bumping the release with one;
- in a container, what rpm expands the macros to on hover, and the spec as
  rpm sees it, after `rpmspec -P`;
- highlighting from the tree-sitter grammar of the specs, with the shell
  code of the scriptlets highlighted as shell;
- the branches of the `%if` that the build skips, faded.

The extension includes the specls binary for Linux, on x86_64 and arm64, glibc
or musl. On macOS and Windows, open the specs of a Linux machine, a container
or WSL with VS Code's remote development: the extension runs there.

specls needs `rpm` for the macros, and a linter: `rpmlint` by default, or
`rpmcrab`.

## Settings

- `specls.server.path`: the command running the server, `specls`, or a
  command running it. By default, the binary of the extension, else `specls`
  from the `PATH`.
- `specls.linter`: the linter, `rpmlint` by default, `rpmcrab`, which is
  safe on specs that are not trusted, without a container, or `none`. A
  container protects the system, but not the workspace, which it can write.
- `specls.shellcheck`: check the scripts with shellcheck, when it is
  installed. On by default.
- `specls.checks`: report the findings of specls's own checks, like the
  undefined macros. On by default. The syntax errors and the inactive
  branches are shown either way.
- `specls.ignore`: the codes of the findings not to report, whatever their
  source, like `["unused-macro", "SC2086"]`.
- `specls.container`: the image of the distribution of the specs, to run the
  server in a container of it.
- `specls.bumpRelease`: offer the actions that bump the release. On by
  default: turn it off for the tools that bump it their way.
- `specls.server.args`: the other arguments of the server, like
  `["--macro-cache", "/var/tmp/specls"]`: see
  [its options](https://github.com/glehmann/specls#options). They come after
  those of the settings above, and win over them.
- `specls.trace.server`: log the messages with the server, in the specls
  output.

To work on the specs of another distribution, run specls in a container of
it, with podman or docker. In the project's `.vscode/settings.json`:

```json
{
  "specls.container": "registry.fedoraproject.org/fedora:45"
}
```

See [In containers](https://github.com/glehmann/specls#in-containers) for
how it works.

The command **specls: Restart the server** starts it again, which a change of
these settings does too.

The server starts only once you trust the workspace: rpmlint has rpm parse its
specs, which runs their shell and Lua code. Until then, the extension only
highlights the specs.
