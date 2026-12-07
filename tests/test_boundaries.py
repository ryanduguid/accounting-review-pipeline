"""Static repository boundary checks for Accounting Review Pipeline.

Standard library only. Enforces invariants stated in AGENTS.md:
1. Offline boundary: only packages/xero-trial-balance-export/ may depend on
   network/OAuth crates (direct Cargo.toml with package aliases and target
   tables, or transitive Cargo.lock), use Rust std::net/core::net APIs, import
   Python network/HTTP modules (including constant-string __import__ /
   importlib.import_module), or invoke external network clients (curl, wget,
   etc.) from production code.
2. Component independence: no component Cargo.toml may path-depend on a sibling
   component, and no component Python production module may import a sibling.
3. Virtual uv workspace root: root pyproject.toml declares no [project] or
   [build-system] and defines a [tool.uv.workspace] table.
4. Root workflow authority: no component under packages/, adapters/ or apps/
   carries a nested .github/ directory or a nested release.yml.

Each helper is paired with both a synthetic negative control (violation fails)
and a positive control (valid input passes).
"""

from __future__ import annotations

import ast
import re
import subprocess
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
COMPONENT_PARENTS = ("packages", "adapters", "apps")
ALLOWED_NETWORK_COMPONENTS = frozenset({"packages/xero-trial-balance-export"})

NETWORK_CRATES = frozenset(
    {
        "actix-web",
        "async-net",
        "async-tls",
        "attohttpc",
        "aws-smithy-http",
        "axum",
        "boring",
        "curl",
        "curl-sys",
        "dns-lookup",
        "ftp",
        "h2",
        "h3",
        "hickory-resolver",
        "http-body",
        "http-client",
        "http-types",
        "hyper",
        "hyper-util",
        "isahc",
        "lettre",
        "minreq",
        "mio",
        "native-tls",
        "nyquest",
        "oauth2",
        "octocrab",
        "openidconnect",
        "openssl",
        "openssl-sys",
        "poem",
        "quinn",
        "reqwest",
        "rocket",
        "rquest",
        "russh",
        "rustls",
        "socket2",
        "ssh2",
        "suppaftp",
        "surf",
        "tiny_http",
        "tokio-native-tls",
        "tokio-rustls",
        "tokio-tungstenite",
        "tonic",
        "trust-dns-resolver",
        "tungstenite",
        "ureq",
        "warp",
        "wreq",
        "xero",
        "xero-rs",
    }
)

NETWORK_EXECUTABLES = frozenset(
    {
        "curl",
        "ftp",
        "http",
        "invoke-restmethod",
        "invoke-webrequest",
        "nc",
        "ncat",
        "netcat",
        "scp",
        "sftp",
        "ssh",
        "telnet",
        "wget",
        "xh",
    }
)

_RUST_NET_API_RE = re.compile(
    r"\b(?:(?:std|core)\s*::\s*net|TcpStream|TcpListener|UdpSocket)\b"
)
_RUST_NESTED_USE_NET_RE = re.compile(
    r"\buse\s+(?:std|core)\s*::\s*\{[^}]*\bnet\b", re.DOTALL
)
_RUST_CMD_ALIAS_RE = re.compile(
    r"\buse\s+std\s*::\s*process\s*::\s*(?:Command|\{[^}]*\bCommand)\s+as\s+([A-Za-z_][A-Za-z0-9_]*)\b",
    re.DOTALL,
)
_SUBPROCESS_CALLS = frozenset({"run", "Popen", "call", "check_call", "check_output"})
_EXEC_KWARGS = frozenset({"args", "command", "cmd"})

PYTHON_NETWORK_MODULES = frozenset(
    {
        "aiohttp",
        "http.client",
        "httpx",
        "requests",
        "socket",
        "urllib.request",
        "urllib3",
    }
)

SIBLING_PYTHON_PACKAGES = frozenset(
    {
        "accounting_excel_toolkit",
        "elizabeth_anne_alexander",
        "evatt",
        "grant_acquittal_workpapers",
        "monthly_close_control_plane",
        "review_ready_gate",
        "xero_trial_balance_export",
    }
)


def tracked_files(root: Path = ROOT) -> list[str]:
    result = subprocess.run(
        ["git", "-C", str(root), "ls-files"],
        capture_output=True,
        text=True,
        check=True,
    )
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


def component_roots(root: Path = ROOT) -> dict[str, Path]:
    found: dict[str, Path] = {}
    for parent in COMPONENT_PARENTS:
        parent_dir = root / parent
        if not parent_dir.is_dir():
            continue
        for child in sorted(parent_dir.iterdir()):
            if child.is_dir() and (
                (child / "Cargo.toml").is_file() or (child / "pyproject.toml").is_file()
            ):
                rel = child.relative_to(root).as_posix()
                found[rel] = child
    return found


def _iter_cargo_dep_tables(manifest: dict[str, object]) -> list[dict[str, object]]:
    tables: list[dict[str, object]] = []
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        table = manifest.get(section)
        if isinstance(table, dict):
            tables.append(table)
    targets = manifest.get("target")
    if isinstance(targets, dict):
        for target_cfg in targets.values():
            if not isinstance(target_cfg, dict):
                continue
            for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                table = target_cfg.get(section)
                if isinstance(table, dict):
                    tables.append(table)
    return tables


def cargo_network_deps(manifest_text: str) -> list[str]:
    """Return sorted network crate names referenced directly in a Cargo.toml (including aliases)."""
    data = tomllib.loads(manifest_text)
    hits: set[str] = set()
    for table in _iter_cargo_dep_tables(data):
        for dep_key, spec in table.items():
            pkg_name = dep_key
            if isinstance(spec, dict) and isinstance(spec.get("package"), str):
                pkg_name = spec["package"]
            if dep_key in NETWORK_CRATES:
                hits.add(dep_key)
            if pkg_name in NETWORK_CRATES:
                hits.add(pkg_name)
    return sorted(hits)


def cargo_lock_network_deps(lock_text: str) -> list[str]:
    """Return sorted transitive network crate names present in a Cargo.lock."""
    data = tomllib.loads(lock_text)
    pkgs = data.get("package", [])
    hits = {
        pkg["name"]
        for pkg in pkgs
        if isinstance(pkg, dict) and isinstance(pkg.get("name"), str) and pkg["name"] in NETWORK_CRATES
    }
    return sorted(hits)


def cargo_sibling_path_deps(
    manifest_text: str,
    manifest_dir: Path,
    owner_component: str,
    components: dict[str, Path],
) -> list[str]:
    """Return path dependencies whose resolved target falls inside another component."""
    data = tomllib.loads(manifest_text)
    resolved_components = {rel: path.resolve() for rel, path in components.items()}
    violations: list[str] = []
    for table in _iter_cargo_dep_tables(data):
        for dep_key, spec in table.items():
            if not isinstance(spec, dict) or not isinstance(spec.get("path"), str):
                continue
            target = (manifest_dir / spec["path"]).resolve()
            for comp_rel, comp_path in resolved_components.items():
                if comp_rel == owner_component:
                    continue
                if target == comp_path or comp_path in target.parents:
                    violations.append(f"{dep_key} -> {comp_rel}")
    return sorted(violations)


def _const_str(node: ast.AST) -> str | None:
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return node.value
    return None


def python_imported_modules(source: str, filename: str = "<memory>") -> set[str]:
    """Extract static imports plus constant-string __import__ / importlib.import_module calls."""
    tree = ast.parse(source, filename=filename)
    imported: set[str] = set()
    importlib_aliases: set[str] = {"importlib"}
    import_module_aliases: set[str] = set()

    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                imported.add(alias.name)
                imported.add(alias.name.split(".")[0])
                if alias.name == "importlib" and alias.asname:
                    importlib_aliases.add(alias.asname)
        elif isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
            imported.add(node.module)
            imported.add(node.module.split(".")[0])
            for alias in node.names:
                imported.add(f"{node.module}.{alias.name}")
                if node.module == "importlib" and alias.name == "import_module":
                    import_module_aliases.add(alias.asname or alias.name)

    for node in ast.walk(tree):
        if not isinstance(node, ast.Call) or not node.args:
            continue
        target_name = _const_str(node.args[0])
        if target_name is None:
            continue
        is_dynamic = False
        if isinstance(node.func, ast.Name) and (
            node.func.id == "__import__" or node.func.id in import_module_aliases
        ):
            is_dynamic = True
        elif (
            isinstance(node.func, ast.Attribute)
            and node.func.attr == "import_module"
            and isinstance(node.func.value, ast.Name)
            and node.func.value.id in importlib_aliases
        ):
            is_dynamic = True
        if is_dynamic:
            imported.add(target_name)
            imported.add(target_name.split(".")[0])
    return imported


def python_forbidden_imports(source: str, forbidden: frozenset[str], filename: str = "<memory>") -> list[str]:
    found = python_imported_modules(source, filename=filename)
    hits: set[str] = set()
    for mod in found:
        for bad in forbidden:
            if mod == bad or mod.startswith(bad + "."):
                hits.add(bad)
    return sorted(hits)


def _normalise_executable(raw: str) -> str:
    name = raw.strip().replace("\\", "/").rsplit("/", 1)[-1].lower()
    return name[:-4] if name.endswith(".exe") else name


def _scan_rust_source(source: str) -> tuple[str, list[str]]:
    """Strip Rust comments and string interiors, returning (code_with_placeholders, literals)."""
    code: list[str] = []
    literals: list[str] = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""
        if ch == "/" and nxt == "/":
            end = source.find("\n", i + 2)
            end = n if end == -1 else end + 1
            code.append("\n" if end <= n and source[end - 1] == "\n" else " ")
            i = end
            continue
        if ch == "/" and nxt == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if source[i : i + 2] == "/*":
                    depth += 1
                    i += 2
                elif source[i : i + 2] == "*/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            code.append(" ")
            continue
        # Char literal such as '"' or '\'' (distinguished from lifetimes like 'a)
        if ch == "'" and i + 2 < n:
            if nxt == "\\" and i + 3 < n and source[i + 3] == "'":
                code.append("''")
                i += 4
                continue
            if nxt != "\\" and source[i + 2] == "'":
                code.append("''")
                i += 3
                continue
        # Raw string literal: r"...", r#"..."#, br#"..."#, cr#"..."#
        raw_start = (
            i + 1
            if ch in ("b", "c") and nxt == "r" and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_"))
            else (i if ch == "r" and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_")) else -1)
        )
        if raw_start != -1:
            j = raw_start + 1
            while j < n and source[j] == "#":
                j += 1
            if j < n and source[j] == '"':
                hashes = j - (raw_start + 1)
                close_seq = '"' + ("#" * hashes)
                end_content = source.find(close_seq, j + 1)
                if end_content == -1:
                    literals.append(source[j + 1 :])
                    code.append(f'"__LIT_{len(literals) - 1}__"')
                    i = n
                else:
                    literals.append(source[j + 1 : end_content])
                    code.append(f'"__LIT_{len(literals) - 1}__"')
                    i = end_content + len(close_seq)
                continue
        # Normal, byte or C string literal: "...", b"...", c"..."
        str_start = (
            i + 1
            if ch in ("b", "c") and nxt == '"' and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_"))
            else (i if ch == '"' else -1)
        )
        if str_start != -1:
            j = str_start + 1
            buf: list[str] = []
            while j < n:
                if source[j] == "\\" and j + 1 < n:
                    buf.append(source[j + 1])
                    j += 2
                elif source[j] == '"':
                    j += 1
                    break
                else:
                    buf.append(source[j])
                    j += 1
            literals.append("".join(buf))
            code.append(f'"__LIT_{len(literals) - 1}__"')
            i = j
            continue
        code.append(ch)
        i += 1
    return "".join(code), literals


def rust_network_violations(source: str) -> list[str]:
    """Detect Rust std::net/core::net APIs and external network-client commands."""
    code_only, literals = _scan_rust_source(source)
    hits: set[str] = set()
    for match in _RUST_NET_API_RE.finditer(code_only):
        hits.add(re.sub(r"\s+", "", match.group(0)))
    if _RUST_NESTED_USE_NET_RE.search(code_only):
        hits.add("std::net")
    cmd_names = {"Command"} | set(_RUST_CMD_ALIAS_RE.findall(code_only))
    cmd_pattern = "|".join(re.escape(name) for name in sorted(cmd_names))
    cmd_re = re.compile(rf'\b(?:{cmd_pattern})\s*::\s*new\s*\(\s*"__LIT_(\d+)__"\s*\)')
    for match in cmd_re.finditer(code_only):
        exe = _normalise_executable(literals[int(match.group(1))])
        if exe in NETWORK_EXECUTABLES:
            hits.add(f"exec:{exe}")
    return sorted(hits)


def python_network_exec_violations(source: str, filename: str = "<memory>") -> list[str]:
    """Detect Python subprocess/os calls invoking external network clients."""
    tree = ast.parse(source, filename=filename)
    subprocess_aliases: set[str] = {"subprocess"}
    os_aliases: set[str] = {"os"}
    direct_exec_aliases: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.name == "subprocess" and alias.asname:
                    subprocess_aliases.add(alias.asname)
                elif alias.name == "os" and alias.asname:
                    os_aliases.add(alias.asname)
        elif isinstance(node, ast.ImportFrom) and node.level == 0:
            if node.module == "subprocess":
                for alias in node.names:
                    if alias.name in _SUBPROCESS_CALLS:
                        direct_exec_aliases.add(alias.asname or alias.name)
            elif node.module == "os":
                for alias in node.names:
                    if alias.name in {"system", "popen"}:
                        direct_exec_aliases.add(alias.asname or alias.name)

    hits: set[str] = set()
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        is_exec_call = (
            isinstance(node.func, ast.Name) and node.func.id in direct_exec_aliases
        ) or (
            isinstance(node.func, ast.Attribute)
            and isinstance(node.func.value, ast.Name)
            and (
                (node.func.value.id in subprocess_aliases and node.func.attr in _SUBPROCESS_CALLS)
                or (node.func.value.id in os_aliases and node.func.attr in {"system", "popen"})
            )
        )
        if not is_exec_call:
            continue
        arg0: ast.AST | None = node.args[0] if node.args else None
        if arg0 is None:
            for kw in node.keywords:
                if kw.arg in _EXEC_KWARGS:
                    arg0 = kw.value
                    break
        if arg0 is None:
            continue
        raw_cmd: str | None = None
        if isinstance(arg0, (ast.List, ast.Tuple)) and arg0.elts:
            raw_cmd = _const_str(arg0.elts[0])
        else:
            cmd_str = _const_str(arg0)
            if cmd_str and cmd_str.split():
                raw_cmd = cmd_str.split()[0].strip("\"'")
        if raw_cmd:
            exe = _normalise_executable(raw_cmd)
            if exe in NETWORK_EXECUTABLES:
                hits.add(f"exec:{exe}")
    return sorted(hits)


def validate_root_virtual_workspace(pyproject_text: str) -> list[str]:
    data = tomllib.loads(pyproject_text)
    errors: list[str] = []
    if "project" in data:
        errors.append("root pyproject.toml must not declare [project]")
    if "build-system" in data:
        errors.append("root pyproject.toml must not declare [build-system]")
    uv_cfg = data.get("tool", {}).get("uv", {}) if isinstance(data.get("tool"), dict) else {}
    if not isinstance(uv_cfg, dict) or not isinstance(uv_cfg.get("workspace"), dict):
        errors.append("root pyproject.toml must declare [tool.uv.workspace]")
    return errors


def nested_workflow_violations(paths: list[str]) -> list[str]:
    violations: list[str] = []
    for rel in paths:
        if not rel.startswith(("packages/", "adapters/", "apps/")):
            continue
        parts = rel.split("/")
        if ".github" in parts[1:]:
            violations.append(rel)
        elif parts[-1] == "release.yml":
            violations.append(rel)
    return sorted(violations)


class BoundaryTests(unittest.TestCase):
    def test_offline_components_have_no_network_dependencies_or_imports(self) -> None:
        components = component_roots()
        self.assertGreaterEqual(len(components), 8)
        self.assertTrue(ALLOWED_NETWORK_COMPONENTS <= set(components))

        # Confirm the allowlisted exporter genuinely uses a network crate so the
        # exception cannot linger unused.
        exporter_manifest = (components["packages/xero-trial-balance-export"] / "Cargo.toml").read_text(
            encoding="utf-8"
        )
        self.assertTrue(cargo_network_deps(exporter_manifest))

        for comp_rel, comp_dir in components.items():
            if comp_rel in ALLOWED_NETWORK_COMPONENTS:
                continue
            manifest = comp_dir / "Cargo.toml"
            if manifest.is_file():
                with self.subTest(manifest=f"{comp_rel}/Cargo.toml"):
                    self.assertEqual(cargo_network_deps(manifest.read_text(encoding="utf-8")), [])
            lockfile = comp_dir / "Cargo.lock"
            if lockfile.is_file():
                with self.subTest(lockfile=f"{comp_rel}/Cargo.lock"):
                    self.assertEqual(cargo_lock_network_deps(lockfile.read_text(encoding="utf-8")), [])

        for rel in tracked_files():
            if not rel.startswith(("packages/", "adapters/", "apps/")):
                continue
            if any(part in rel for part in ("/tests/", "/differential/", "/benches/", "/examples/", "/fuzz/", "/tools/")):
                continue
            comp_rel = "/".join(rel.split("/")[:2])
            if comp_rel in ALLOWED_NETWORK_COMPONENTS:
                continue
            if rel.endswith(".py"):
                with self.subTest(module=rel):
                    src = (ROOT / rel).read_text(encoding="utf-8")
                    self.assertEqual(python_forbidden_imports(src, PYTHON_NETWORK_MODULES, filename=rel), [])
                    self.assertEqual(python_network_exec_violations(src, filename=rel), [])
            elif rel.endswith(".rs"):
                with self.subTest(rust_source=rel):
                    src = (ROOT / rel).read_text(encoding="utf-8")
                    self.assertEqual(rust_network_violations(src), [])

    def test_components_do_not_depend_on_siblings(self) -> None:
        components = component_roots()
        for comp_rel, comp_dir in components.items():
            manifest = comp_dir / "Cargo.toml"
            if manifest.is_file():
                with self.subTest(manifest=f"{comp_rel}/Cargo.toml"):
                    self.assertEqual(
                        cargo_sibling_path_deps(
                            manifest.read_text(encoding="utf-8"),
                            comp_dir,
                            comp_rel,
                            components,
                        ),
                        [],
                    )

        for rel in tracked_files():
            if not rel.endswith(".py") or not rel.startswith(("packages/", "adapters/", "apps/")):
                continue
            if "/tests/" in rel or "/differential/" in rel:
                continue
            own_pkg = rel.split("/")[1].replace("-", "_")
            forbidden = SIBLING_PYTHON_PACKAGES - {own_pkg}
            with self.subTest(module=rel):
                src = (ROOT / rel).read_text(encoding="utf-8")
                self.assertEqual(python_forbidden_imports(src, forbidden, filename=rel), [])

    def test_root_pyproject_is_virtual_uv_workspace(self) -> None:
        text = (ROOT / "pyproject.toml").read_text(encoding="utf-8")
        self.assertEqual(validate_root_virtual_workspace(text), [])

    def test_no_nested_github_dirs_or_nested_release_workflows(self) -> None:
        self.assertEqual(nested_workflow_violations(tracked_files()), [])

    def test_controls_cargo_network_and_sibling_checks(self) -> None:
        # Negative controls: aliased crate, target-scoped crate, newer client crate, transitive lock, sibling path
        bad_alias = '[dependencies]\nclient = { package = "reqwest", version = "0.12" }\n'
        bad_target = '[target."cfg(windows)".dependencies]\nureq = "3"\n'
        bad_new_client = '[dependencies]\nnyquest = "0.4"\n'
        good_manifest = '[dependencies]\nserde = "1"\n'
        self.assertEqual(cargo_network_deps(bad_alias), ["reqwest"])
        self.assertEqual(cargo_network_deps(bad_target), ["ureq"])
        self.assertEqual(cargo_network_deps(bad_new_client), ["nyquest"])
        self.assertEqual(cargo_network_deps(good_manifest), [])

        bad_rust = (
            "use std::{fs, net::TcpStream};\n"
            "use core::net::SocketAddr;\n"
            "use std::process::Command as Cmd;\n"
            'fn fetch() { let _ = std::process::Command::new("curl.exe"); let _ = Cmd::new(r#"wget"#); }\n'
        )
        good_rust = (
            "// Offline module: no std::net or TcpStream\n"
            "/* outer /* nested */ core::net is unused */\n"
            "let quote = '\"';\n"
            'let msg = "diagnostic: std::net::TcpStream and Command::new(\\"curl\\") // inside string";\n'
            'let raw = r#"/* still string */ core::net::UdpSocket Command::new("wget")"#;\n'
            'fn ok() { let _ = std::process::Command::new("git"); }\n'
        )
        self.assertEqual(
            rust_network_violations(bad_rust),
            ["TcpStream", "core::net", "exec:curl", "exec:wget", "std::net"],
        )
        self.assertEqual(rust_network_violations(good_rust), [])

        bad_lock = '[[package]]\nname = "hyper"\nversion = "1.0.0"\n'
        good_lock = '[[package]]\nname = "serde"\nversion = "1.0.0"\n'
        self.assertEqual(cargo_lock_network_deps(bad_lock), ["hyper"])
        self.assertEqual(cargo_lock_network_deps(good_lock), [])

        components = component_roots()
        owner = "packages/review-ready-gate"
        bad_sibling = '[dependencies]\nexp = { path = "../xero-trial-balance-export" }\n'
        good_local = '[dependencies]\nhelper = { path = "subcrate" }\n'
        self.assertEqual(
            cargo_sibling_path_deps(bad_sibling, components[owner], owner, components),
            ["exp -> packages/xero-trial-balance-export"],
        )
        self.assertEqual(
            cargo_sibling_path_deps(good_local, components[owner], owner, components),
            [],
        )

    def test_controls_python_imports_workspace_and_nested_workflows(self) -> None:
        # Negative and positive controls for static + dynamic Python imports and external network execs
        bad_py = (
            "import importlib\n"
            "import os as o\n"
            "import subprocess as sp\n"
            "from subprocess import run as sp_run\n"
            "from os import popen\n"
            "from urllib import request\n"
            "m1 = __import__('httpx')\n"
            "m2 = importlib.import_module('socket')\n"
            "sp.run(['curl', 'https://example.invalid'])\n"
            "sp_run(args=['/usr/bin/wget', 'https://example.invalid'])\n"
            "sp.Popen(args='ftp example.invalid')\n"
            "o.system(command='nc example.invalid 80')\n"
            "popen('ssh host')\n"
        )
        good_py = (
            "import subprocess\n"
            "from urllib.parse import urlsplit\n"
            "import decimal\n"
            "subprocess.run(['git', 'status'])\n"
            "subprocess.run(args=['git', 'diff'])\n"
        )
        self.assertEqual(
            python_forbidden_imports(bad_py, PYTHON_NETWORK_MODULES),
            ["httpx", "socket", "urllib.request"],
        )
        self.assertEqual(python_forbidden_imports(good_py, PYTHON_NETWORK_MODULES), [])
        self.assertEqual(
            python_network_exec_violations(bad_py),
            ["exec:curl", "exec:ftp", "exec:nc", "exec:ssh", "exec:wget"],
        )
        self.assertEqual(python_network_exec_violations(good_py), [])

        # Workspace controls
        bad_ws = '[project]\nname = "root"\n[build-system]\nrequires = []\n'
        bad_ws_type = '[tool.uv]\nworkspace = "invalid"\n'
        good_ws = '[tool.uv.workspace]\nmembers = []\n'
        self.assertEqual(len(validate_root_virtual_workspace(bad_ws)), 3)
        self.assertEqual(len(validate_root_virtual_workspace(bad_ws_type)), 1)
        self.assertEqual(validate_root_virtual_workspace(good_ws), [])

        # Nested workflow controls
        self.assertEqual(
            nested_workflow_violations(
                [
                    ".github/workflows/ci.yml",
                    "packages/evatt/.github/workflows/ci.yml",
                    "packages/evatt/release.yml",
                    "packages/evatt/src/main.rs",
                ]
            ),
            ["packages/evatt/.github/workflows/ci.yml", "packages/evatt/release.yml"],
        )


if __name__ == "__main__":
    unittest.main()
