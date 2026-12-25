#!/usr/bin/env python3
"""Check that specls works in a container from this system, with podman or docker.

specls downloads the static binary of its version in the image, unless it is static itself: that
version must be released. On Windows, the URIs are those of VS Code, like file:///c%3A/specs.

It needs Python 3.10, which is newer than the one of macOS.

    cargo build
    tests/container.py target/debug/specls
"""

import json
import os
import queue
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import url2pathname

from distros import Server

IMAGE = "registry.fedoraproject.org/fedora:45"
SPEC = """\
Name:           demo
Version:        1.0
Release:        1%{?dist}
Summary:        Demo
License:        MIT
Patch0:         demo.patch
Patch1:         missing.patch

%description
Demo.

%build
echo $HOME

%files
%{_bindir}/demo
"""
BUILD_TIMEOUT = 2700
LINT_TIMEOUT = 180


def uri(path):
    """The URI of `path`, as VS Code writes it."""
    drive, colon, rest = path.as_uri().removeprefix("file:///").partition(":")
    return f"file:///{drive.lower()}%3A{rest}" if colon else path.as_uri()


def check(specls, workspace):
    """What is wrong in the answers of `specls` on a spec of `workspace`."""
    spec = workspace / "demo.spec"
    spec.write_text(SPEC, newline="\n")
    (workspace / "demo.patch").touch()
    server = Server([specls, "--container", IMAGE], workspace, os.environ, None)
    wrong = []
    try:
        root = {"rootUri": uri(workspace), "processId": None, "capabilities": {}}
        server.request("initialize", root, 30)
        server.send(method="initialized", params={})
        document = {"uri": uri(spec), "languageId": "rpmspec", "version": 1, "text": SPEC}
        server.send(method="textDocument/didOpen", params={"textDocument": document})
        at = {
            "textDocument": {"uri": uri(spec)},
            "position": {"line": SPEC.splitlines().index("%{_bindir}/demo"), "character": 4},
        }
        start = time.monotonic()
        hover = server.request("textDocument/hover", at, BUILD_TIMEOUT)
        print(f"ready in {time.monotonic() - start:.0f} s", flush=True)
        if "rpm expands" not in json.dumps(hover):
            wrong.append(f"rpm doesn't expand the macros: {hover}")

        expected = {"no-%prep-section", "SC2086", "patch-not-found"}
        deadline = time.monotonic() + LINT_TIMEOUT
        while not expected <= {d.get("code") for d in server.diagnostics}:
            if time.monotonic() > deadline:
                break
            try:
                server.receive(1)
            except queue.Empty:
                pass
        if lost := expected - {d.get("code") for d in server.diagnostics}:
            wrong.append(f"no finding {', '.join(lost)}")
        # The other patch is in the workspace, which the container must see.
        lines = [
            d["range"]["start"]["line"]
            for d in server.diagnostics
            if d.get("code") == "patch-not-found"
        ]
        if lines != [6]:
            wrong.append(f"the patches not found are on the lines {lines}")

        # The macro files of the container, which the editor opens on this system.
        definitions = server.request("textDocument/definition", at, 30) or []
        files = [Path(url2pathname(urlsplit(d["uri"]).path)) for d in definitions]
        if not files or not all("%_bindir" in f.read_text() for f in files if f.exists()):
            wrong.append(f"the definitions are {definitions}")
        wrong += [f"{f} is not on this system" for f in files if not f.exists()]

        # A file that specls writes in the workspace.
        finding = [d for d in server.diagnostics if d.get("code") == "no-%prep-section"]
        if finding:
            params = {
                "textDocument": {"uri": uri(spec)},
                "range": finding[0]["range"],
                "context": {"diagnostics": finding},
            }
            actions = server.request("textDocument/codeAction", params, 30)
            suppress = next(a for a in actions if a["title"].startswith("Suppress"))
            server.request("workspace/executeCommand", suppress["command"], 30)
            rpmlintrc = workspace / "demo.rpmlintrc"
            if not rpmlintrc.exists() or "no-%prep-section" not in rpmlintrc.read_text():
                wrong.append("the filter of the finding is not in demo.rpmlintrc")
        if server.shown:
            wrong.append(f"specls told the user: {server.shown}")
    finally:
        server.process.kill()
    return wrong


def main():
    specls = Path(sys.argv[1]).resolve()
    # In the current directory, as the virtual machines don't share all those of the system. The
    # name has characters that the URIs encode.
    with tempfile.TemporaryDirectory(prefix="a, b+", dir=".", ignore_cleanup_errors=True) as tmp:
        try:
            wrong = check(specls, Path(tmp).resolve())
        except (queue.Empty, RuntimeError) as e:
            wrong = [f"{type(e).__name__}: {e}"]
    if wrong:
        sys.exit("\n".join(f"- {problem}" for problem in wrong))
    print("ok")


if __name__ == "__main__":
    main()
