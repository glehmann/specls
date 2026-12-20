# specls for VS Code

RPM spec files in VS Code, with [specls](https://github.com/glehmann/specls),
a language server for them:

- the findings of [rpmcrab](https://github.com/plusky/rpmcrab) or
  [rpmlint](https://github.com/rpm-software-management/rpmlint) as you type,
  with fixes, and specls' own checks, like undefined macros or missing
  patches;
- completion of the tags, macros, architectures and package names of the
  dependencies;
- go to definition, references, rename and hover for the macros, tags and
  packages;
- highlighting from the tree-sitter grammar of the specs, with the shell
  code of the scriptlets highlighted as shell.

The extension includes the specls binary for Linux, on x86_64 and arm64, glibc
or musl. On macOS and Windows, open the specs of a Linux machine, a container
or WSL with VS Code's remote development: the extension runs there.

specls needs `rpm` for the macros, and a linter: `rpmcrab` by default, or
`rpmlint`.

## Settings

- `specls.server.path`: the command running the server, `specls`, or a
  command running it. By default, the binary of the extension, else `specls`
  from the `PATH`.
- `specls.server.args`: its arguments, like `["--linter", "rpmlint"]`: see
  [its options](https://github.com/glehmann/specls#options).
- `specls.trace.server`: log the messages with the server, in the specls
  output.

The command **specls: Restart the server** starts it again, which a change of
these settings does too.

In a project of [xcraft](https://github.com/glehmann/xcraft), xcraft runs
specls in its lint image, with its own code actions. In the project's
`.vscode/settings.json`:

```json
{
  "specls.server.path": "xcraft",
  "specls.server.args": ["lsp"]
}
```

VS Code runs the server command of a workspace's settings only once you trust
the workspace.
