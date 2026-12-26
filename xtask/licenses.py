#!/usr/bin/env python3
"""Write src/licenses.tsv, the licenses that specls describes on hover.

It takes the names and the approvals of SPDX, the categories of ScanCode, and the old names from
Fedora's package fedora-license-data, which must be installed.

    xtask/licenses.py 3.29.0    # the version of the SPDX license list
"""

import json
import sys
import urllib.request
from collections import defaultdict
from pathlib import Path

SPDX = "https://raw.githubusercontent.com/spdx/license-list-data/v{}/json/{}.json"
SCANCODE = "https://scancode-licensedb.aboutcode.org/index.json"
FEDORA = "/usr/share/fedora-license-data/licenses/fedora-licenses.json"
HEADER = """\
# Written by xtask/licenses.py: don't edit it.
# The names and the approvals are those of the SPDX license list {}, https://spdx.org/licenses/.
# The categories are those of ScanCode LicenseDB, https://scancode-licensedb.aboutcode.org/, by
# nexB Inc. and others, under CC-BY-4.0, https://creativecommons.org/licenses/by/4.0/.
# The old names are those of fedora-license-data, under CC0-1.0.
# A license is: identifier, name, category, and o when OSI approved, f when FSF libre, d when
# deprecated, x for an exception. An old name is: =, old name, the identifiers separated by |.
"""


def fetch(url):
    with urllib.request.urlopen(url, timeout=60) as answer:
        return json.load(answer)


def main():
    version = sys.argv[1]
    categories = {}
    for license in fetch(SCANCODE):
        others = license.get("other_spdx_license_keys") or []
        for key in [license.get("spdx_license_key"), *others]:
            categories.setdefault(key, license["category"])
    lines = []

    def add(id, name, flags):
        letters = "".join(letter for letter, on in flags.items() if on)
        lines.append("\t".join([id, " ".join(name.split()), categories.get(id, ""), letters]))

    for license in fetch(SPDX.format(version, "licenses"))["licenses"]:
        flags = {
            "o": license["isOsiApproved"],
            "f": license.get("isFsfLibre"),
            "d": license["isDeprecatedLicenseId"],
        }
        add(license["licenseId"], license["name"], flags)
    for exception in fetch(SPDX.format(version, "exceptions"))["exceptions"]:
        flags = {"d": exception["isDeprecatedLicenseId"], "x": True}
        add(exception["licenseExceptionId"], exception["name"], flags)

    names = defaultdict(set)
    for license in json.loads(Path(FEDORA).read_text()).values():
        for name in license.get("fedora", {}).get("legacy-abbreviation") or []:
            names[name].add(license["license"]["expression"])
    for name, ids in names.items():
        if ids != {name}:
            lines.append("\t".join(["=", name, "|".join(sorted(ids))]))

    path = Path(__file__).parent.parent / "src/licenses.tsv"
    path.write_text(HEADER.format(version) + "\n".join(sorted(lines, key=str.lower)) + "\n")
    print(f"{path}: {len(lines)} lines")


if __name__ == "__main__":
    main()
