#!/usr/bin/env python3
"""Check that specls works in a container of each distribution of the README, but openEuler.

For each of them, specls builds its image and checks a spec through the language server
protocol, as an editor does. The images are pulled in a temporary podman storage, removed at
the end, so those of the user are neither used nor changed.

It needs podman, the network and a static specls:

    CC_x86_64_unknown_linux_musl=musl-gcc cargo build --target x86_64-unknown-linux-musl
    tests/distros.py            # all the distributions
    tests/distros.py leap fedora
"""

import argparse
import json
import os
import platform
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path


@dataclass
class Distro:
    image: str
    # Whether its repositories have rpmlint.
    rpmlint: bool = True
    # Whether specls reads the packages of its repositories.
    packages: bool = True


DISTROS = {
    "fedora": Distro("registry.fedoraproject.org/fedora:45"),
    "tumbleweed": Distro("registry.opensuse.org/opensuse/tumbleweed:latest", packages=False),
    "leap": Distro("registry.opensuse.org/opensuse/leap:16.1", packages=False),
    "mageia": Distro("docker.io/library/mageia:10"),
    # EL8 and EL9 have rpmlint 1, and EL10 rpmlint 2, from EPEL.
    "alma8": Distro("docker.io/library/almalinux:8"),
    "alma9": Distro("docker.io/library/almalinux:9"),
    "alma10": Distro("docker.io/library/almalinux:10"),
    "rocky9": Distro("quay.io/rockylinux/rockylinux:9"),
    "rocky10": Distro("quay.io/rockylinux/rockylinux:10"),
    "stream9": Distro("quay.io/centos/centos:stream9"),
    "stream10": Distro("quay.io/centos/centos:stream10"),
    # Its EPEL package has another name.
    "oracle10": Distro("container-registry.oracle.com/os/oraclelinux:10", rpmlint=False),
    "amazon": Distro("public.ecr.aws/amazonlinux/amazonlinux:2023"),
    # Disabled, as its mirrors are too slow: building the image takes more than 30 minutes in CI.
    # "openeuler": Distro("docker.io/openeuler/openeuler:24.03-lts-sp4"),
    "xcp-ng": Distro("ghcr.io/xcp-ng/xcp-ng-build-env:8.3", rpmlint=False),
}

SPEC = """\
Name:           demo
Version:        1.0
Release:        1%{?dist}
Summary:        Demo
License:        MIT
Source0:        demo.tar.gz
BuildRequires:  gcc
BuildRequires:  no-such-package

%description
Demo.

%prep
%setup -q

%install
%setup -q
cp demo $undefined

%files
%{_bindir}/demo
"""

# Filters in two files, as rpmlint loads only the last one it is given before 2.9.
FILTERS = {"a.rpmlintrc": "no-%build-section", "b.rpmlintrc": "invalid-url"}

# The macro packages are installed one by one, and their failures ignored: fewer than this means
# that specls found or installed nearly none.
MACRO_PACKAGES = 10

# The mirrors of some distributions are slow.
BUILD_TIMEOUT = 1800
LINT_TIMEOUT = 60
# A distribution that fails in this time is tested again.
RETRY_TIME = 600


class Server:
    """specls, with its messages read on a thread."""

    def __init__(self, cmd, cwd, env, log):
        self.process = subprocess.Popen(
            cmd, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log
        )
        self.messages = queue.Queue()
        self.diagnostics = []
        self.shown = []
        self.id = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        while True:
            length = 0
            while line := self.process.stdout.readline().strip():
                name, _, value = line.partition(b":")
                if name.lower() == b"content-length":
                    length = int(value)
            if not length:
                self.messages.put(None)
                return
            self.messages.put(json.loads(self.process.stdout.read(length)))

    def send(self, **message):
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n%s" % (len(body), body))
        self.process.stdin.flush()

    def receive(self, timeout):
        """The next message, once its diagnostics or its text for the user are kept."""
        message = self.messages.get(timeout=timeout)
        if message is None:
            raise RuntimeError(f"specls exited with {self.process.wait()}")
        match message.get("method"):
            case "textDocument/publishDiagnostics":
                self.diagnostics = message["params"]["diagnostics"]
            case "window/showMessage":
                self.shown.append(message["params"]["message"])
            case str() if "id" in message:
                self.send(id=message["id"], result=None)
        return message

    def request(self, method, params, timeout):
        self.id += 1
        self.send(id=self.id, method=method, params=params)
        deadline = time.monotonic() + timeout
        while True:
            message = self.receive(max(0.1, deadline - time.monotonic()))
            if message.get("id") == self.id and "method" not in message:
                return message.get("result")


def problems(distro, server):
    """What is wrong in the findings of the spec."""
    found = {(d.get("source"), d.get("code")) for d in server.diagnostics}
    codes = {code for _, code in found}
    wrong = []
    if (("rpmlint", "setup-not-in-prep") in found) != distro.rpmlint:
        wrong.append("no finding of rpmlint" if distro.rpmlint else "rpmlint is now available")
    if filtered := codes & set(FILTERS.values()):
        wrong.append(f"the filters of the rpmlintrc files are ignored: {', '.join(filtered)}")
    if not any(source == "shellcheck" for source, _ in found):
        wrong.append("no finding of shellcheck")
    missing = [
        SPEC.splitlines()[d["range"]["start"]["line"]].split()[-1]
        for d in server.diagnostics
        if d.get("code") == "package-not-found"
    ]
    if missing != (["no-such-package"] if distro.packages else []):
        wrong.append(f"the packages not found are {missing}")
    told = [m for m in server.shown if distro.rpmlint or "rpmlint" not in m]
    if told:
        wrong.append(f"specls told the user: {told}")
    return wrong


def check(distro, specls, tmp):
    """The problems of specls in `distro`, with its files in `tmp`."""
    workspace, cache, run = tmp / "workspace", tmp / "cache", tmp / "run"
    for path in (workspace, cache, run):
        path.mkdir(mode=0o700)
    spec = workspace / "demo.spec"
    spec.write_text(SPEC)
    for name, check_name in FILTERS.items():
        (workspace / name).write_text(f'addFilter("{check_name}")\n')
    env = podman_env(tmp)

    def podman(*args):
        return subprocess.run(
            ["podman", *args], env=env, check=True, capture_output=True, text=True
        ).stdout.strip()

    with open(tmp / "log", "w") as log:
        cmd = [specls, "--container", distro.image, "--macro-cache", cache]
        server = Server(cmd, workspace, env, log)
        try:
            root = {"rootUri": workspace.as_uri(), "processId": None, "capabilities": {}}
            server.request("initialize", root, 10)
            server.send(method="initialized", params={})
            document = {"uri": spec.as_uri(), "languageId": "rpmspec", "version": 1, "text": SPEC}
            server.send(method="textDocument/didOpen", params={"textDocument": document})
            line = SPEC.splitlines().index("%{_bindir}/demo")
            position = {"line": line, "character": 4}
            params = {"textDocument": {"uri": spec.as_uri()}, "position": position}
            hover = server.request("textDocument/hover", params, BUILD_TIMEOUT)
            deadline = time.monotonic() + LINT_TIMEOUT
            while (wrong := problems(distro, server)) and time.monotonic() < deadline:
                try:
                    server.receive(1)
                except queue.Empty:
                    pass
            params["position"] = {"line": SPEC.splitlines().index("%setup -q"), "character": 1}
            manual = json.dumps(server.request("textDocument/hover", params, 10))
            server.request("shutdown", None, 10)
            server.send(method="exit")
            server.process.stdin.close()
            server.process.wait(10)
        finally:
            server.process.kill()
    if "rpm expands" not in json.dumps(hover):
        wrong.append("rpm doesn't expand the macros")
    if "**%setup**" not in manual:
        wrong.append("no manual of rpm")

    derived = podman("images", "--filter", "label=specls.base", "--format", "{{.ID}}")

    def run_in(image, script):
        return podman("run", "--rm", "--network=none", image, "sh", "-c", script)

    dist = "rpm --eval '%{?dist}'"
    before, after = run_in(distro.image, dist), run_in(derived, dist)
    if before != after:
        wrong.append(f"%dist is {after!r} instead of {before!r}")
    count = int(run_in(derived, "rpm -qa | grep -c -- -macros || true"))
    if count < MACRO_PACKAGES:
        wrong.append(f"only {count} packages of macros")
    return wrong


def podman_env(tmp):
    """The environment for podman to keep all its files in `tmp`, its database too."""
    storage = tmp / "storage.conf"
    storage.write_text(
        "[storage]\n"
        'driver = "overlay"\n'
        f'graphroot = "{tmp}/data/containers/storage"\n'
        f'runroot = "{tmp}/run/containers"\n'
    )
    # systemd, the default, needs the session of the user, which is not in this runtime directory.
    conf = tmp / "containers.conf"
    conf.write_text('[engine]\ncgroup_manager = "cgroupfs"\n')
    return os.environ | {
        "XDG_DATA_HOME": f"{tmp}/data",
        "XDG_RUNTIME_DIR": f"{tmp}/run",
        "CONTAINERS_STORAGE_CONF": str(storage),
        "CONTAINERS_CONF_OVERRIDE": str(conf),
    }


def test(name, specls):
    """The problems of the distribution `name`, the log if any, and the time taken."""
    start = time.monotonic()
    # Not in /tmp, which may be in memory.
    tmp = Path(tempfile.mkdtemp(prefix=f"specls-{name}-", dir="/var/tmp"))
    try:
        wrong = check(DISTROS[name], specls, tmp)
    except queue.Empty:
        wrong = ["specls didn't answer in time"]
    except subprocess.CalledProcessError as e:
        wrong = [f"{e}: {e.stderr.strip()}"]
    except (OSError, RuntimeError, ValueError) as e:
        wrong = [f"{type(e).__name__}: {e}"]
    log = tmp / "log"
    lines = log.read_text(errors="replace").splitlines() if wrong and log.exists() else []
    # The files of the images belong to other users, which only podman can remove.
    remove = ["podman", "unshare", "rm", "-rf", tmp / "data", tmp / "run"]
    subprocess.run(remove, env=podman_env(tmp), capture_output=True, check=False)
    shutil.rmtree(tmp, ignore_errors=True)
    if tmp.exists():
        print(f"{name}: {tmp} is left to remove", file=sys.stderr)
    return wrong, lines, time.monotonic() - start


def passes(name, specls):
    """Whether the distribution `name` passes, at the second try if its mirrors failed."""
    for retry in (True, False):
        wrong, log, seconds = test(name, specls)
        retry = retry and seconds < RETRY_TIME
        result = ("retry" if retry else "FAILED") if wrong else "ok"
        lines = [f"{result:6} {name} ({seconds:.0f} s)"]
        lines += [f"       - {problem}" for problem in wrong]
        lines += [f"       | {line}" for line in log]
        print("\n".join(lines), flush=True)
        if not (wrong and retry):
            return not wrong


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("names", nargs="*", metavar="NAME", help=f"among {', '.join(DISTROS)}")
    parser.add_argument("-j", "--jobs", type=int, default=3, help="how many at once (default: 3)")
    default = f"target/{platform.machine()}-unknown-linux-musl/debug/specls"
    parser.add_argument("--specls", type=Path, default=Path(__file__).parent.parent / default)
    args = parser.parse_args()
    if unknown := set(args.names) - set(DISTROS):
        parser.error(f"unknown distributions: {', '.join(unknown)}")
    specls = args.specls.resolve()
    if not specls.exists():
        parser.error(f"no {specls}: build it, or give another with --specls")

    names = args.names or list(DISTROS)
    with ThreadPoolExecutor(args.jobs) as pool:
        results = pool.map(lambda name: passes(name, specls), names)
    failed = [name for name, passed in zip(names, results) if not passed]
    if failed:
        sys.exit(f"failed: {', '.join(failed)}")


if __name__ == "__main__":
    main()
