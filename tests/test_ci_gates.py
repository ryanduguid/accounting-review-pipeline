# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

"""Hold the released `release-policy check-gates` to the one gate case its own
test data lacks: a gate moved into an occupied workflow whose pull request
declares the source's removed jobs. RELEASE_POLICY names the binary; the
joined-conformance changes job downloads the pinned release and sets it.
"""

import json
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BINARY = os.environ.get("RELEASE_POLICY")
OLD_GATE = "pipeline-gates"
NEEDS = "    needs: [dependency-audit, changes, rust, macos-mccp, python-coverage, windows-workspace, upload-coverage]\n"
DESTINATION = "devcontainer.yml"


def job_ids(text):
    jobs = text.split("\njobs:\n", 1)[1]
    return sorted(line[2:-1] for line in jobs.splitlines() if line.startswith("  ") and not line.startswith("   ")
                  and line.endswith(":") and not line.lstrip().startswith("#"))


@unittest.skipUnless(BINARY, "RELEASE_POLICY names the released binary")
class OccupiedDestinationTests(unittest.TestCase):
    def run_fixture(self, declaration):
        base = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        aggregate = base.split(f"\n  {OLD_GATE}:\n", 1)[1]
        self.assertIn(NEEDS, aggregate)
        aggregate = aggregate.replace(NEEDS, "", 1)
        # The destination keeps every job it already has, so only the source's jobs go.
        kept = job_ids((ROOT / ".github/workflows" / DESTINATION).read_text(encoding="utf-8"))
        stubs = "".join(f"  {job}:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n" for job in kept)
        head = (f"# removed-jobs: {declaration}\nname: ci\n\non: pull_request\n\njobs:\n{stubs}"
                f"  replacement:\n    name: {OLD_GATE}\n    needs: [{', '.join(kept)}]\n" + aggregate)
        with tempfile.TemporaryDirectory() as directory:
            repo, home = Path(directory) / "repo", Path(directory) / "home"
            workflows = repo / ".github/workflows"
            workflows.mkdir(parents=True)
            home.mkdir()
            env = {key: os.environ[key] for key in ("PATH", "TEMP", "TMP") if key in os.environ}
            env.update(HOME=str(home), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                       GITHUB_EVENT_NAME="pull_request",
                       RESULTS=json.dumps({job: {"result": "success"} for job in kept}))
            identity = ("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false")

            def git(*args):
                subprocess.run(["git", *args], cwd=repo, env=env, check=True, capture_output=True, timeout=10)  # nosec B603 B607
            for source in (ROOT / ".github/workflows").glob("*.yml"):
                (workflows / source.name).write_bytes(source.read_bytes())
            git("init", "--quiet", "--initial-branch=main")
            git("add", "--", ".github/workflows")
            git(*identity, "commit", "--quiet", "-m", "Base fixture")
            git("checkout", "--quiet", "-b", "change")
            (workflows / "ci.yml").unlink()
            (workflows / DESTINATION).write_text(head, encoding="utf-8")
            git("add", "--all", "--", ".github/workflows")
            git(*identity, "commit", "--quiet", "-m", "Move fixture")
            git("checkout", "--quiet", "main")
            (repo / ".github/first-parent-control.txt").write_text("base advances\n", encoding="utf-8")
            git("add", "--", ".github/first-parent-control.txt")
            git(*identity, "commit", "--quiet", "-m", "Advance base fixture")
            git(*identity, "merge", "--quiet", "--no-ff", "change", "-m", "Synthetic pull request merge")
            return subprocess.run(  # nosec B603: the pinned binary with a fixed argument list
                [BINARY, "check-gates", f".github/workflows/{DESTINATION}", "replacement", "--no-results", "--exempt", "codecov"],
                cwd=repo, env=env, capture_output=True, text=True, timeout=10)

    def test_declared_source_removals_are_accepted(self):
        # The destination keeps a changes job of its own, so only the others are removed.
        result = self.run_fixture("dependency-audit, rust, macos-mccp, python-coverage, windows-workspace, upload-coverage, pipeline-gates")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_an_undeclared_source_removal_still_fails(self):
        result = self.run_fixture("dependency-audit, rust, macos-mccp, python-coverage, upload-coverage, pipeline-gates")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("windows-workspace", result.stderr)


PIN_PATTERNS = {
    "version": r"^\s*POLICY_VERSION: (.+)$",
    "sha256": r"^\s*POLICY_SHA256: (.+)$",
    "archive": r"^\s*archive=(\"\$RUNNER_TEMP/release-policy-.+)$",
    "url": r"^\s*\"(https://github\.com/ryanduguid/release-policy/releases/download/.+)\"\s*\\?$",
}


class PinTests(unittest.TestCase):
    """Every workflow copy of the binary's download, version and digest agrees,
    the conformance test step's own copy included."""

    def test_every_copy_of_the_pin_is_identical(self):
        found = {name: [] for name in PIN_PATTERNS}
        for workflow in sorted((ROOT / ".github/workflows").glob("*.yml")):
            text = workflow.read_text(encoding="utf-8")
            for name, pattern in PIN_PATTERNS.items():
                found[name] += [(workflow.name, value) for value in re.findall(pattern, text, re.MULTILINE)]
        copies = len(found["sha256"])
        self.assertGreater(copies, 1)
        for name, entries in found.items():
            self.assertEqual(len(entries), copies, f"{name}: every copy needs one {name} literal")
            self.assertEqual(len({value for _, value in entries}), 1, f"{name} differs between copies: {entries}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
