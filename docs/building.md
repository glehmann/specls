# Building and releasing

## Building

```sh
cargo build --release
```

specls parses the specs with [tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec). The parser is
in `grammar/`. It is generated from [a fork](https://gitlab.com/gleh/tree-sitter-rpmspec/-/tree/rpmls) that has the
fixes of the grammar specls relies on.

`xtask/licenses.py` writes `src/licenses.tsv`, the licenses that the hover describes. Run it on Fedora, with
`fedora-license-data` installed, and give it the [version of the SPDX license
list](https://github.com/spdx/license-list-data/releases).

To build a static binary, which runs in containers of any distribution:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl
```

The release workflow builds the binaries of macOS on Linux too, because GitHub often lacks machines with macOS. With
[uv](https://docs.astral.sh/uv/) installed, `xtask/macos.py` does the same, and checks the oldest macOS that the binary
supports:

```sh
rustup target add aarch64-apple-darwin
xtask/macos.py aarch64-apple-darwin
```

The CI runs these binaries on macOS, with the tests that take the one of `SPECLS`:

```sh
SPECLS=/path/to/specls cargo test --test check --test lsp
```

The other builds, like those of macOS and Windows, download the static binary of their version for `--container`. That
version must be released: until then, use a static binary to try `--container`.

`cargo test` runs the unit tests, and `tests/lsp.rs`, which runs the server through the protocol. The VS Code extension
has its own tests, in `editor/vscode`: `npm test` runs them in VS Code.

`tests/distros.py` checks that specls works in a container of each distribution it supports: rpmlint, ShellCheck, the
expansion of the macros, `%dist`, the packages of macros and those of the repositories. It needs podman, the network and
the static binary, and takes about a minute by distribution. It keeps the images in a temporary storage, so it doesn't
touch yours. When a distribution fails, it prints the log and tries once more, because mirrors fail at times:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --target x86_64-unknown-linux-musl
tests/distros.py            # all the distributions
tests/distros.py leap mageia
```

The CI runs it on every push, and every day, as the distributions change too.

`tests/container.py` checks `--container` from the system it runs on: the workspace that the container sees, the macro
files that the editor opens, and the files that specls writes. It uses your podman or docker, and keeps the image there.
Unless your specls is static, the container runs the released one of the same version:

```sh
cargo build
tests/container.py target/debug/specls
```

The CI runs it every day on Linux, macOS and Windows.

## Packages

`dist/specls.spec` builds the RPM package of Fedora and openSUSE, without network. It takes the sources of a release
and the crates of `specls-VERSION-vendor.tar.xz`, which the release workflow attaches to each release. Its `Version`
must be the version of the release, like those of `Cargo.toml` and of the VS Code extension.

- COPR builds it with `.copr/Makefile`. The release workflow triggers the build through the webhook of the
  `COPR_WEBHOOK` secret.
- OBS builds it with a source service, which takes the spec from `main` and downloads the sources of the release. The
  release workflow runs that service with the token of the `OBS_TOKEN` secret.

## Releases

`cargo xtask release VERSION` makes a release. It sets the version of the crate, of the VS Code extension and of the
spec, with a changelog entry of git's user, and runs the tests. It then commits, tags and pushes to `main`.
