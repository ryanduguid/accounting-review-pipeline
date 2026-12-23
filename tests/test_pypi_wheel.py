# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
"""The final PyPI wheels hold the released executables and say what they are."""

import base64
import csv
import email
import hashlib
import io
import runpy
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

from tools import pypi_wheel

SCRIPT = Path(pypi_wheel.__file__)
DOCUMENTS = {"LICENSE": b"licence\n", "NOTICE": b"notice\n", "README.md": b"readme\n"}


def archive(folder: Path, name: str, target: str, files: dict[str, bytes]) -> Path:
    path = folder / f"{name}-9.8.7-{target}"
    if target.endswith(".zip"):
        with zipfile.ZipFile(path, "w") as bundle:
            for member, data in files.items():
                bundle.writestr(member, data)
    else:
        with tarfile.open(path, "w:gz") as bundle:
            for member, data in files.items():
                item = tarfile.TarInfo(member)
                item.size = len(data)
                bundle.addfile(item, io.BytesIO(data))
    return path


def released(folder: Path, name: str, target: str) -> tuple[Path, dict[str, bytes]]:
    suffix = ".exe" if target.endswith(".zip") else ""
    commands = {
        command + suffix: f"#!python {command} {target}\0\r\n".encode()
        for command in pypi_wheel.PROJECTS[name].commands
    }
    files = {**commands, **DOCUMENTS, "Unicode-LICENSE.txt": b"unicode\r\n"}
    return archive(folder, name, target, files), commands


@pytest.mark.parametrize("target", pypi_wheel.TARGETS)
@pytest.mark.parametrize("name", pypi_wheel.PROJECTS)
def test_wheel_holds_the_released_files(name: str, target: str, tmp_path: Path) -> None:
    source, commands = released(tmp_path, name, target)
    wheel = pypi_wheel.build(source, tmp_path)
    stem = f"{name.replace('-', '_')}-9.8.7"
    tags = pypi_wheel.TARGETS[target]
    assert wheel.name == f"{stem}-py3-none-{tags}.whl"
    with zipfile.ZipFile(wheel) as bundle:
        members = {item.filename: bundle.read(item) for item in bundle.infolist()}
        modes = {item.filename: item.external_attr >> 16 for item in bundle.infolist()}
    info = f"{stem}.dist-info"
    scripts = {f"{stem}.data/scripts/{command}": data for command, data in commands.items()}
    licences = {
        f"{info}/licenses/LICENSE": b"licence\n",
        f"{info}/licenses/NOTICE": b"notice\n",
        f"{info}/licenses/Unicode-LICENSE.txt": b"unicode\r\n",
    }
    generated = {f"{info}/{file}" for file in ("METADATA", "WHEEL", "RECORD")}
    assert members.keys() == scripts.keys() | licences.keys() | generated
    assert members.items() >= (scripts | licences).items()
    assert all(modes[path] == (0o100755 if path in scripts else 0o100644) for path in members)

    rows = list(csv.reader(members[f"{info}/RECORD"].decode().splitlines()))
    assert [row[0] for row in rows] == list(members)
    assert rows.pop() == [f"{info}/RECORD", "", ""]
    for path, digest, size in rows:
        expected = base64.urlsafe_b64encode(hashlib.sha256(members[path]).digest())
        assert (digest, size) == (f"sha256={expected.decode().rstrip('=')}", str(len(members[path])))

    described = email.message_from_bytes(members[f"{info}/WHEEL"])
    assert described.get_all("Tag") == [f"py3-none-{tag}" for tag in tags.split(".")]


@pytest.mark.parametrize("name", pypi_wheel.PROJECTS)
def test_page_says_it_is_final_and_where_to_go(name: str) -> None:
    project = pypi_wheel.PROJECTS[name]
    message = email.message_from_string(pypi_wheel.metadata(name, "9.8.7", ["LICENSE", "NOTICE"]))
    assert (message["Name"], message["Version"]) == (name, "9.8.7")
    assert message.get_all("License-File") == ["LICENSE", "NOTICE"]
    page = message.get_payload()
    assert f"**This is the final PyPI release of `{name}`.** It contains the Rust program." in page
    assert f"{pypi_wheel.REPOSITORY}/releases)" in page
    crate_link = f"[crates.io](https://crates.io/crates/{name})"
    on_crates_io = {"monthly-close-control-plane", "xero-trial-balance-export"}
    assert (crate_link in page) == (name in on_crates_io)
    assert f"`uvx --from {name}==9.8.7 {project.commands[0]} --help`" in page
    assert f"{pypi_wheel.PLATFORMS}. Keep the `==9.8.7`" in page
    assert "gone" in page
    for text in (*project.commands, *project.modules):
        assert f"`{text}`" in page
    manifest = (SCRIPT.parents[1] / "packages" / name / "Cargo.toml").read_text(encoding="utf-8")
    assert f'description = "{project.summary}"' in manifest


def test_equal_archives_give_equal_wheels(tmp_path: Path) -> None:
    source, _ = released(tmp_path, "review-ready-gate", "x86_64-pc-windows-msvc.zip")
    first, second = tmp_path / "1", tmp_path / "2"
    first.mkdir()
    second.mkdir()
    built = [pypi_wheel.build(source, folder).read_bytes() for folder in (first, second)]
    assert built[0] == built[1]


def test_unexpected_archives_are_refused(tmp_path: Path) -> None:
    linux, windows = "x86_64-unknown-linux-musl.tar.gz", "x86_64-pc-windows-msvc.zip"
    name = "xero-trial-balance-export"
    with pytest.raises(SystemExit, match="not a release platform archive"):
        pypi_wheel.build(archive(tmp_path, "evatt", linux, DOCUMENTS), tmp_path)
    with pytest.raises(SystemExit, match="lacks xero-tb-auth$"):
        pypi_wheel.build(archive(tmp_path, name, linux, {**DOCUMENTS, "export-tb": b""}), tmp_path)
    with pytest.raises(SystemExit, match="not at the top level"):
        pypi_wheel.build(archive(tmp_path, name, windows, {"../export-tb.exe": b""}), tmp_path)
    folder = tmp_path / f"{name}-9.8.7-aarch64-apple-darwin.tar.gz"
    with tarfile.open(folder, "w:gz") as bundle:
        item = tarfile.TarInfo("export-tb")
        item.type = tarfile.DIRTYPE
        bundle.addfile(item)
    with pytest.raises(SystemExit, match="not a regular file"):
        pypi_wheel.build(folder, tmp_path)
    assert not list(tmp_path.glob("*.whl"))


def test_command_line(tmp_path: Path, monkeypatch, capsys) -> None:
    source, _ = released(tmp_path, "elizabeth-anne-alexander", "aarch64-apple-darwin.tar.gz")
    monkeypatch.setattr(sys, "argv", ["pypi_wheel.py", str(source), str(tmp_path)])
    runpy.run_path(str(SCRIPT), run_name="__main__")
    assert Path(capsys.readouterr().out.strip()).is_file()
    monkeypatch.setattr(sys, "argv", ["pypi_wheel.py"])
    with pytest.raises(SystemExit, match="usage"):
        runpy.run_path(str(SCRIPT), run_name="__main__")
