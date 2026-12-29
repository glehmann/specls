#!/usr/bin/env python3
"""Build the release binary of macOS on Linux: GitHub often lacks machines with macOS.

Usage: xtask/macos.py aarch64-apple-darwin

It needs uv, which runs cargo-zigbuild, and the target in rustup.
"""

import os
import struct
import subprocess
import sys

ZIGBUILD = ["uvx", "--from", "cargo-zigbuild==0.25.1", "--with", "ziglang==0.17.1", "cargo-zigbuild"]


def minimum_version(path):
    """The oldest macOS that runs the binary, from its LC_BUILD_VERSION or LC_VERSION_MIN_MACOSX."""
    with open(path, "rb") as file:
        data = file.read()
    offset = 32
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        command, size = struct.unpack_from("<II", data, offset)
        if command in (0x32, 0x24):
            version = struct.unpack_from("<I", data, offset + (12 if command == 0x32 else 8))[0]
            return f"{version >> 16}.{version >> 8 & 255}"
        offset += size
    return None


target = sys.argv[1]
# zig requires a more recent macOS than Rust by default.
rust = subprocess.check_output(["rustc", "--print", "deployment-target", "--target", target], text=True)
variable, version = rust.strip().split("=")
command = [*ZIGBUILD, "zigbuild", "--locked", "--release", "--target", target]
subprocess.run(command, env={**os.environ, variable: version}, check=True)
binary = f"target/{target}/release/specls"
found = minimum_version(binary)
if found != version:
    sys.exit(f"{binary} requires macOS {found}, rather than {version}")
print(f"{binary} requires macOS {found}")
