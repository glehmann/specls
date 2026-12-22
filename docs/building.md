# Building and releasing

## Building

```sh
cargo build --release
```

specls parses the specs with [tree-sitter-rpmspec](https://gitlab.com/cryptomilk/tree-sitter-rpmspec). The parser is
in `grammar/`. It is generated from [a fork](https://gitlab.com/gleh/tree-sitter-rpmspec/-/tree/rpmls) that has the
fixes of the grammar specls relies on.

To build a static binary, which runs in containers of any distribution:

```sh
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl
```

`cargo test` runs the unit tests, and `tests/lsp.rs`, which runs the server through the protocol. The VS Code extension
has its own tests, in `editor/vscode`: `npm test` runs them in VS Code.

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
