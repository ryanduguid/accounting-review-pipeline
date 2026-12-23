# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
"""Write a project's final PyPI wheel from one of its released archives.

    python3 tools/pypi_wheel.py ARCHIVE OUT_DIR

ARCHIVE is <project>-<version>-<target>.tar.gz or .zip from a GitHub release,
already checked against its attested SHA256SUMS. The wheel holds the archive's
executables byte for byte as its scripts, with its licence files. It prints the
wheel's path. .github/workflows/final-pypi-wheels.yml runs it.
"""

import base64
import hashlib
import re
import sys
import tarfile
import zipfile
from pathlib import Path
from typing import NamedTuple

REPOSITORY = "https://github.com/ryanduguid/accounting-review-pipeline"


class Project(NamedTuple):
    title: str
    summary: str
    commands: tuple[str, ...]
    modules: tuple[str, ...]
    last_python: str
    old_licence: str
    upgrade: str
    on_crates_io: bool = False


PROJECTS = {
    "monthly-close-control-plane": Project(
        "Monthly Close Controls",
        "Offline monthly close controls and verified review evidence",
        ("close-control",),
        ("closecontrol",),
        "0.2.0",
        "MIT",
        "The 0.2.0 commands and options still work. Write options in full: some shortened forms"
        " no longer do. A file that passed before can now need review: 2 more controls check"
        " movements for the month outside the balance sheet and every account's year-to-date"
        " roll-forward.",
        on_crates_io=True,
    ),
    "review-ready-gate": Project(
        "Workpaper Review Gate",
        "Offline workpaper completeness and tie-out controls",
        ("review-ready",),
        ("reviewready",),
        "0.3.0",
        "Apache-2.0",
        "The 0.3.0 commands and options still work. Write options in full: some shortened forms"
        " no longer do. The checks are stricter, so a pack that 0.3.0 passed needs more before"
        " it can be `READY`. In the `bas`, `month_end` and `year_end` profiles, list every bank"
        " account's trial balance `AccountID` under `bank_accounts` in the self-review, and give"
        " `bank_rec.csv` a reconciled row for each that agrees with the trial balance. A `bas`"
        " self-review must also declare `reporting_method` (`simpler` or `full`) and"
        " `submission_stage` (`draft`), and the trial balance must hold every account in"
        " `gst_control_gl.csv` with a balance that agrees with that file.",
    ),
    "xero-trial-balance-export": Project(
        "Xero Trial Balance Export",
        "Read-only Xero trial-balance export with exact balance controls",
        ("export-tb", "xero-tb-auth"),
        ("auth", "export_tb", "token_store", "xero_client"),
        "0.1.15",
        "MIT",
        "The 0.1.15 commands and options still work. Run `xero-tb-auth`"
        " once after upgrading: the export now also reads the organisation's base currency,"
        " GST basis and country code, which needs one more read-only permission.",
        on_crates_io=True,
    ),
    "elizabeth-anne-alexander": Project(
        "Xero Ledger Review Gate",
        "A fixed-policy, synthetic-data review boundary for AI-assisted Xero trial-balance analysis",
        ("elizabeth-anne-alexander",),
        ("elizabeth_anne_alexander",),
        "0.2.6",
        "MIT",
        "The 0.2.6 commands and options still work. The gate accepts synthetic data only.",
    ),
}

# Each release target's wheel platform tags. The Linux executables are static
# (musl), so they need no particular C library; the macOS versions are the
# minimums the executables declare.
TARGETS = {
    "x86_64-unknown-linux-musl.tar.gz": (
        "manylinux_2_12_x86_64.manylinux2010_x86_64.musllinux_1_1_x86_64"
    ),
    "aarch64-unknown-linux-musl.tar.gz": (
        "manylinux_2_17_aarch64.manylinux2014_aarch64.musllinux_1_1_aarch64"
    ),
    "x86_64-apple-darwin.tar.gz": "macosx_10_12_x86_64",
    "aarch64-apple-darwin.tar.gz": "macosx_11_0_arm64",
    "x86_64-pc-windows-msvc.zip": "win_amd64",
    "aarch64-pc-windows-msvc.zip": "win_arm64",
}
PLATFORMS = (  # The same tags in words.
    "Linux on x86_64 (glibc 2.12 or musl 1.1, or later) and arm64 (glibc 2.17 or musl 1.1, or"
    " later), macOS 10.12 or later on Intel and 11 or later on Apple silicon, and Windows on"
    " x86_64 and arm64"
)


def read_archive(path: Path) -> dict[str, bytes]:
    """The archive's files by name; anything but a top-level file is refused."""
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            files = {item.filename: archive.read(item) for item in archive.infolist()}
    else:
        files = {}
        # The caller names the archive; build() has matched its name to a release platform.
        with tarfile.open(path) as archive:  # NOSONAR
            for item in archive:
                source = archive.extractfile(item) if item.isreg() else None
                if source is None:
                    raise SystemExit(f"{path.name}: {item.name} is not a regular file")
                files[item.name] = source.read()
    if any("/" in name or "\\" in name for name in files):
        raise SystemExit(f"{path.name}: a member is not at the top level")
    return files


def code_list(names: tuple[str, ...]) -> str:
    quoted = [f"`{name}`" for name in names]
    return " and ".join([", ".join(quoted[:-1]), quoted[-1]] if len(quoted) > 1 else quoted)


def page(name: str, version: str) -> str:
    """The PyPI project page, in Markdown."""
    project = PROJECTS[name]
    tag = f"{name}/v{version}"
    release = f"{REPOSITORY}/releases/tag/{tag}"
    source = f"{REPOSITORY}/tree/{tag}/packages/{name}"
    later = f"[GitHub releases]({REPOSITORY}/releases)"
    if project.on_crates_io:
        later += f" and [crates.io](https://crates.io/crates/{name})"
    command = "commands" if len(project.commands) > 1 else "command"
    module = "modules" if len(project.modules) > 1 else "module"
    are = "are" if len(project.modules) > 1 else "is"
    pinned = f"{name}=={version}"
    return f"""# {project.title}

**This is the final PyPI release of `{name}`.** It contains the Rust program.

- **Installs:** the {command} {code_list(project.commands)}. Run `pip install {pinned}`, or
  use it without installing: `uvx --from {pinned} {project.commands[0]} --help`.
- **Platforms:** {PLATFORMS}. Keep the `=={version}`: on any other platform, a plain
  `pip install {name}` installs the old Python {project.last_python} without a warning. There,
  try building the Rust program from its [source]({source}) with Cargo; those platforms
  are untested.
- **New versions:** {later}. PyPI will not receive any.
- **Removed:** the old Python {module} {code_list(project.modules)} {are} gone. Code that
  imports from version {project.last_python} must run the {command} instead.
- **Upgrading:** {project.upgrade}
- **Licence:** AGPL-3.0-or-later with the attribution terms in `NOTICE`. Version
  {project.last_python} was released under {project.old_licence}.

This wheel holds the unchanged executable from GitHub release
[{tag}]({release}).
The [README]({source}#readme) explains how to use it, and the
[release notes]({REPOSITORY}/blob/{tag}/packages/{name}/RELEASE_NOTES.md)
list every change.
"""


def metadata(name: str, version: str, licences: list[str]) -> str:
    fields = [
        "Metadata-Version: 2.4",
        f"Name: {name}",
        f"Version: {version}",
        f"Summary: {PROJECTS[name].summary}",
        "Author: Ryan Duguid",
        "License-Expression: AGPL-3.0-or-later",
        *(f"License-File: {licence}" for licence in licences),
        "Classifier: Environment :: Console",
        "Classifier: Intended Audience :: Financial and Insurance Industry",
        "Classifier: Programming Language :: Rust",
        "Classifier: Topic :: Office/Business :: Financial :: Accounting",
        f"Project-URL: Releases, {REPOSITORY}/releases",
        f"Project-URL: Source, {REPOSITORY}/tree/{name}/v{version}/packages/{name}",
        "Description-Content-Type: text/markdown",
    ]
    return "\n".join([*fields, "", page(name, version)])


def build(archive: Path, out: Path) -> Path:
    """Write the wheel for `archive` into `out` and return its path."""
    targets = "|".join(map(re.escape, TARGETS))
    match = re.fullmatch(rf"({'|'.join(PROJECTS)})-(\d+\.\d+\.\d+)-({targets})", archive.name)
    if match is None:
        raise SystemExit(f"not a release platform archive: {archive.name}")
    name, version, target = match.groups()
    tags = TARGETS[target]
    files = read_archive(archive)
    suffix = ".exe" if target.endswith(".zip") else ""
    scripts = [command + suffix for command in PROJECTS[name].commands]
    missing = {*scripts, "LICENSE", "NOTICE", "README.md"} - files.keys()
    if missing:
        raise SystemExit(f"{archive.name} lacks {', '.join(sorted(missing))}")
    licences = sorted(files.keys() - {*scripts, "README.md"})

    stem = f"{name.replace('-', '_')}-{version}"
    info = f"{stem}.dist-info"
    wheel = "Wheel-Version: 1.0\nGenerator: pypi_wheel.py\nRoot-Is-Purelib: false\n"
    wheel += "".join(f"Tag: py3-none-{tag}\n" for tag in tags.split("."))
    members = {f"{stem}.data/scripts/{script}": files[script] for script in scripts}
    members[f"{info}/METADATA"] = metadata(name, version, licences).encode()
    members[f"{info}/WHEEL"] = wheel.encode()
    members |= {f"{info}/licenses/{licence}": files[licence] for licence in licences}
    record = ""
    for path, data in members.items():
        digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
        record += f"{path},sha256={digest},{len(data)}\n"
    members[f"{info}/RECORD"] = f"{record}{info}/RECORD,,\n".encode()

    result = out / f"{stem}-py3-none-{tags}.whl"
    with zipfile.ZipFile(result, "x", zipfile.ZIP_DEFLATED) as bundle:
        for path, data in members.items():
            entry = zipfile.ZipInfo(path)  # dated 1980-01-01, so equal inputs give equal wheels
            entry.compress_type = zipfile.ZIP_DEFLATED
            entry.create_system = 3  # Unix, so installers read the mode below
            entry.external_attr = (0o100755 if "/scripts/" in path else 0o100644) << 16
            bundle.writestr(entry, data)
    return result


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("usage: pypi_wheel.py ARCHIVE OUT_DIR")
    print(build(Path(sys.argv[1]), Path(sys.argv[2])))
