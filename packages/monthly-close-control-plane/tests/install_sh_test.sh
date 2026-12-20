#!/usr/bin/env bash
# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

# Deterministic offline test suite for packages/monthly-close-control-plane/install.sh.
# Fabricates local release fixtures and fake tool shims; makes zero network calls.

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "$0")" && pwd)"
PKG_DIR="$(cd -- "${SCRIPT_DIR}/.." && pwd)"
INSTALLER="${PKG_DIR}/install.sh"
VERSION_FILE="${PKG_DIR}/VERSION"
PINNED_VERSION="$(tr -d '\r\n' < "$VERSION_FILE")"

PYTHON_BIN=""
if command -v python3 >/dev/null 2>&1; then
    PYTHON_BIN="python3"
elif command -v python >/dev/null 2>&1; then
    PYTHON_BIN="python"
else
    printf 'error: python3 or python is required to build deterministic test tar archives\n' >&2
    exit 1
fi

WORK_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/mccp-install-sh-test.XXXXXX")"
cleanup() {
    rm -rf -- "$WORK_ROOT"
}
trap cleanup EXIT

PASS_COUNT=0

pass() {
    PASS_COUNT=$((PASS_COUNT + 1))
    printf 'PASS: %s\n' "$1"
}

fail() {
    printf 'FAIL: %s\n' "$1" >&2
    exit 1
}

assert_contains() {
    haystack="$1"
    needle="$2"
    label="$3"
    case "$haystack" in
        *"$needle"*) ;;
        *)
            fail "${label}: expected output to contain '${needle}', got: ${haystack}"
            ;;
    esac
}

file_sha256() {
    "$PYTHON_BIN" - "$1" <<'PY'
import hashlib, sys
from pathlib import Path
print(hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest())
PY
}

make_fake_uname_dir() {
    dir="$1"
    fake_os="$2"
    fake_arch="$3"
    mkdir -p -- "$dir"
    cat > "${dir}/uname" <<EOF
#!/bin/sh
case "\${1:-}" in
    -s) printf '%s\n' '${fake_os}' ;;
    -m) printf '%s\n' '${fake_arch}' ;;
    *) printf '%s %s\n' '${fake_os}' '${fake_arch}' ;;
esac
EOF
    chmod -- 0755 "${dir}/uname"
}

# Build a deterministic tar.gz fixture using Python's tarfile module.
# mode: valid | licence-files | traversal | absolute | drive | symlink | hardlink | hardlink-bin | dup-member |
#       dup-licence-file | dir-entry | extra | missing-bin
build_tar_fixture() {
    archive_path="$1"
    version_printed="$2"
    mode="$3"
    "$PYTHON_BIN" - "$archive_path" "$version_printed" "$mode" <<'PY'
import io
import sys
import tarfile

archive_path, version_printed, mode = sys.argv[1], sys.argv[2], sys.argv[3]

def add_bytes(tf, name, data, file_mode=0o644):
    info = tarfile.TarInfo(name=name)
    info.size = len(data)
    info.mode = file_mode
    tf.addfile(info, io.BytesIO(data))

binary_script = f"#!/bin/sh\nprintf '%s\\n' '{version_printed}'\n".encode("utf-8")

with tarfile.open(archive_path, "w:gz") as tf:
    if mode not in ("missing-bin", "symlink", "hardlink-bin"):
        add_bytes(tf, "close-control", binary_script, 0o755)
    add_bytes(tf, "LICENSE", b"AGPL-3.0-or-later\n")
    add_bytes(tf, "NOTICE", b"Copyright 2026 Ryan Duguid\n")
    add_bytes(tf, "README.md", b"# Monthly Close Controls\n")
    if mode == "traversal":
        add_bytes(tf, "../escape.txt", b"escape\n")
    elif mode == "absolute":
        add_bytes(tf, "/tmp/escape.txt", b"escape\n")
    elif mode == "drive":
        add_bytes(tf, "C:evil.txt", b"escape\n")
    elif mode == "symlink":
        info = tarfile.TarInfo(name="close-control")
        info.type = tarfile.SYMTYPE
        info.linkname = "/bin/sh"
        tf.addfile(info)
    elif mode == "hardlink":
        info = tarfile.TarInfo(name="NOTICE")
        info.type = tarfile.LNKTYPE
        info.linkname = "LICENSE"
        tf.addfile(info)
    elif mode == "hardlink-bin":
        info = tarfile.TarInfo(name="close-control")
        info.type = tarfile.LNKTYPE
        info.linkname = "LICENSE"
        tf.addfile(info)
    elif mode == "dup-member":
        add_bytes(tf, "LICENSE", b"duplicate\n")
    elif mode == "dir-entry":
        info = tarfile.TarInfo(name="subdir")
        info.type = tarfile.DIRTYPE
        info.mode = 0o755
        tf.addfile(info)
    elif mode == "extra":
        add_bytes(tf, "unexpected.txt", b"surprise\n")
    if mode in ("licence-files", "dup-licence-file"):
        for name in ("Python-LICENSE.txt", "Rust-COPYRIGHT-library.html", "THIRD-PARTY-LICENSES.txt", "Unicode-LICENSE.txt"):
            add_bytes(tf, name, b"licence\n")
    if mode == "dup-licence-file":
        add_bytes(tf, "THIRD-PARTY-LICENSES.txt", b"duplicate\n")
PY
}

write_sums() {
    sums_path="$1"
    archive_name="$2"
    digest="$3"
    style="${4:-lf}"
    "$PYTHON_BIN" - "$sums_path" "$archive_name" "$digest" "$style" <<'PY'
import sys
from pathlib import Path

sums_path, archive_name, digest, style = sys.argv[1:5]
other = "0" * 64
if style == "crlf-star":
    content = f"{other} *monthly-close-control-plane-1.6.1.tar.gz\r\n{digest} *{archive_name}\r\n"
elif style == "duplicate":
    content = f"{digest}  {archive_name}\n{digest}  {archive_name}\n"
elif style == "missing":
    content = f"{other}  monthly-close-control-plane-1.6.1.tar.gz\n"
elif style == "malformed":
    content = f"not-a-valid-hash  {archive_name}\n"
else:
    # A release also lists its MCP Bundle, which the installer must pass over.
    content = f"{other}  monthly-close-control-plane-1.6.1.tar.gz\n{digest}  {archive_name}\n{other}  monthly-close-control-plane.mcpb\n"
Path(sums_path).write_bytes(content.encode("utf-8"))
PY
}

assert_tmpdir_clean() {
    dir="$1"
    label="$2"
    leftover="$(find "$dir" -mindepth 1 -maxdepth 1 2>/dev/null || true)"
    if [ -n "$leftover" ]; then
        fail "${label}: temporary directory not cleaned up: ${leftover}"
    fi
}

# 1. Default version in install.sh matches packages/monthly-close-control-plane/VERSION
test_default_version_sync() {
    default_ver="$(sed -n 's/^DEFAULT_VERSION="\([^"]*\)"$/\1/p' "$INSTALLER")"
    if [ "$default_ver" != "$PINNED_VERSION" ]; then
        fail "version-sync: install.sh DEFAULT_VERSION='${default_ver}' != VERSION='${PINNED_VERSION}'"
    fi
    pass "default version matches packages/monthly-close-control-plane/VERSION (${PINNED_VERSION})"
}

# 2. Valid install on Linux x86_64
test_valid_install_linux_x86_64() {
    case_dir="${WORK_ROOT}/valid-linux-x64"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/bin"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
    build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "licence-files"
    digest="$(file_sha256 "${rel_dir}/${archive}")"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "$dest_dir" 2>&1)" \
        || fail "valid-linux-x64 failed: ${out}"

    assert_contains "$out" "Installed close-control ${PINNED_VERSION}" "valid-linux-x64"
    [ -x "${dest_dir}/close-control" ] || fail "valid-linux-x64: binary not executable"
    ver="$("${dest_dir}/close-control" --version)"
    [ "$ver" = "close-control ${PINNED_VERSION}" ] || fail "valid-linux-x64: unexpected version '${ver}'"
    assert_tmpdir_clean "$tmp_dir" "valid-linux-x64"
    pass "valid install on Linux x86_64 from an archive with the licence files"
}

# 3. Spaces in install dir, CRLF + '*' SHA256SUMS, Darwin arm64, and shasum -a 256 fallback
test_spaces_crlf_darwin_arm64_shasum_fallback() {
    case_dir="${WORK_ROOT}/spaces-darwin-arm64"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/dir with spaces/my bin"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Darwin" "arm64"

    # Build a PATH without sha256sum so shasum -a 256 fallback is exercised.
    # Provide a portable shasum shim backed by Python if system shasum is absent.
    fallback_dir="${case_dir}/shasum-only"
    mkdir -p -- "$fallback_dir"
    sh_abs="$(type -P sh)"
    for tool in tr mkdir cp mv rm chmod mktemp tar gzip cat sed basename find; do
        tool_path="$(type -P "$tool" 2>/dev/null || true)"
        if [ -n "$tool_path" ] && [ -x "$tool_path" ]; then
            cat > "${fallback_dir}/${tool}" <<EOF
#!${sh_abs}
exec "${tool_path}" "\$@"
EOF
            chmod -- 0755 "${fallback_dir}/${tool}"
        fi
    done
    cp "${shim_dir}/uname" "${fallback_dir}/uname"
    if command -v shasum >/dev/null 2>&1; then
        shasum_path="$(command -v shasum)"
        cat > "${fallback_dir}/shasum" <<EOF
#!${sh_abs}
exec "${shasum_path}" "\$@"
EOF
    else
        py_abs="$(command -v "$PYTHON_BIN")"
        cat > "${fallback_dir}/shasum" <<EOF
#!${sh_abs}
# Minimal shasum -a 256 shim for environments lacking Perl shasum (e.g. Git Bash)
if [ "\${1:-}" = "-a" ] && [ "\${2:-}" = "256" ]; then
    shift 2
    if [ "\${1:-}" = "--" ]; then shift; fi
    "${py_abs}" -c 'import hashlib,sys; from pathlib import Path; p=sys.argv[1]; print(hashlib.sha256(Path(p).read_bytes()).hexdigest() + "  " + p)' "\$1"
    exit \$?
fi
exit 1
EOF
    fi
    chmod -- 0755 "${fallback_dir}/shasum"

    archive="monthly-close-control-plane-${PINNED_VERSION}-aarch64-apple-darwin.tar.gz"
    build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "valid"
    digest="$(file_sha256 "${rel_dir}/${archive}")"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "crlf-star"

    out="$(PATH="${fallback_dir}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        "$sh_abs" "$INSTALLER" --install-dir "$dest_dir" 2>&1)" \
        || fail "spaces-darwin-arm64 failed: ${out}"

    assert_contains "$out" "Installed close-control ${PINNED_VERSION}" "spaces-darwin-arm64"
    ver="$("${dest_dir}/close-control" --version)"
    [ "$ver" = "close-control ${PINNED_VERSION}" ] || fail "spaces-darwin-arm64: got '${ver}'"
    assert_tmpdir_clean "$tmp_dir" "spaces-darwin-arm64"
    pass "spaces in install-dir, CRLF SHA256SUMS, Darwin arm64 and shasum -a 256 fallback"
}

# 4. Remaining Unix targets (Linux aarch64 and Darwin x86_64)
test_remaining_unix_targets() {
    for pair in "Linux:aarch64:aarch64-unknown-linux-musl" "Darwin:x86_64:x86_64-apple-darwin"; do
        os_val="${pair%%:*}"
        rest="${pair#*:}"
        arch_val="${rest%%:*}"
        triple="${rest#*:}"

        case_dir="${WORK_ROOT}/target-${triple}"
        rel_dir="${case_dir}/release"
        shim_dir="${case_dir}/shims"
        dest_dir="${case_dir}/bin"
        tmp_dir="${case_dir}/tmp"
        mkdir -p -- "$rel_dir" "$tmp_dir"
        make_fake_uname_dir "$shim_dir" "$os_val" "$arch_val"

        archive="monthly-close-control-plane-${PINNED_VERSION}-${triple}.tar.gz"
        build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "valid"
        digest="$(file_sha256 "${rel_dir}/${archive}")"
        write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

        out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
            CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
            sh "$INSTALLER" --install-dir "$dest_dir" 2>&1)" \
            || fail "target-${triple} failed: ${out}"
        assert_contains "$out" "Installed close-control ${PINNED_VERSION}" "target-${triple}"
        assert_tmpdir_clean "$tmp_dir" "target-${triple}"
    done
    pass "Linux aarch64 and Darwin x86_64 targets"
}

# 5. Reject invalid versions (including 'latest')
test_invalid_versions() {
    for bad_ver in "latest" "v${PINNED_VERSION}" "1.6" "01.6.1" "1.6.1." "../1.6.1"; do
        set +e
        out="$(sh "$INSTALLER" --version "$bad_ver" --install-dir "${WORK_ROOT}/unused" 2>&1)"
        rc=$?
        set -e
        [ "$rc" -ne 0 ] || fail "invalid-version '${bad_ver}' unexpectedly succeeded"
        assert_contains "$out" "Invalid version" "invalid-version-${bad_ver}"
    done
    pass "rejects invalid versions including 'latest'"
}

# 6. Unsupported OS and architecture fail closed
test_unsupported_os_and_arch() {
    for pair in "Linux:riscv64:Unsupported architecture" "FreeBSD:x86_64:Unsupported OS" "MINGW64_NT-10.0:x86_64:install.ps1"; do
        os_val="${pair%%:*}"
        rest="${pair#*:}"
        arch_val="${rest%%:*}"
        expected_msg="${rest#*:}"

        shim_dir="${WORK_ROOT}/unsup-${os_val}-${arch_val}"
        make_fake_uname_dir "$shim_dir" "$os_val" "$arch_val"

        set +e
        out="$(PATH="${shim_dir}:${PATH}" sh "$INSTALLER" --install-dir "${WORK_ROOT}/unused" 2>&1)"
        rc=$?
        set -e
        [ "$rc" -ne 0 ] || fail "unsupported ${os_val}/${arch_val} unexpectedly succeeded"
        assert_contains "$out" "$expected_msg" "unsupported-${os_val}-${arch_val}"
    done
    pass "unsupported OS and architecture fail closed"
}

# 7. Unavailable release
test_unavailable_release() {
    case_dir="${WORK_ROOT}/unavailable"
    rel_dir="${case_dir}/empty-release"
    shim_dir="${case_dir}/shims"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "${case_dir}/bin" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "unavailable-release unexpectedly succeeded"
    assert_contains "$out" "not found" "unavailable-release"
    assert_tmpdir_clean "$tmp_dir" "unavailable-release"
    pass "unavailable release fails closed and cleans up temp dir"
}

# 8. Corrupt archive (even with valid SHA256SUMS)
test_corrupt_archive() {
    case_dir="${WORK_ROOT}/corrupt-archive"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/bin"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
    printf 'not a gzip tar archive at all\n' > "${rel_dir}/${archive}"
    digest="$(file_sha256 "${rel_dir}/${archive}")"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "$dest_dir" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "corrupt-archive unexpectedly succeeded"
    [ ! -e "${dest_dir}/close-control" ] || fail "corrupt-archive wrote destination binary"
    assert_tmpdir_clean "$tmp_dir" "corrupt-archive"
    pass "corrupt archive rejected"
}

# 9. Hash mismatch preserves existing binary
test_hash_mismatch_preserves_existing() {
    case_dir="${WORK_ROOT}/hash-mismatch"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/bin"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$dest_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    printf '#!/usr/bin/env sh\nprintf "close-control 1.6.0\\n"\n' > "${dest_dir}/close-control"
    chmod -- 0755 "${dest_dir}/close-control"

    archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
    build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "valid"
    bad_hash="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$bad_hash" "lf"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "$dest_dir" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "hash-mismatch unexpectedly succeeded"
    assert_contains "$out" "SHA-256 mismatch" "hash-mismatch"
    existing_ver="$("${dest_dir}/close-control" --version)"
    [ "$existing_ver" = "close-control 1.6.0" ] || fail "hash-mismatch overwrote existing binary: ${existing_ver}"
    assert_tmpdir_clean "$tmp_dir" "hash-mismatch"
    pass "hash mismatch fails closed and preserves existing binary"
}

# 10. Duplicate, missing and malformed SHA256SUMS entries
test_sha256sums_edge_cases() {
    for style_expect in "duplicate:appears 2 times" "missing:was not found" "malformed:Invalid SHA256SUMS digest"; do
        style="${style_expect%%:*}"
        expected_msg="${style_expect#*:}"

        case_dir="${WORK_ROOT}/sums-${style}"
        rel_dir="${case_dir}/release"
        shim_dir="${case_dir}/shims"
        tmp_dir="${case_dir}/tmp"
        mkdir -p -- "$rel_dir" "$tmp_dir"
        make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

        archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
        build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "valid"
        digest="$(file_sha256 "${rel_dir}/${archive}")"
        write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "$style"

        set +e
        out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
            CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
            sh "$INSTALLER" --install-dir "${case_dir}/bin" 2>&1)"
        rc=$?
        set -e
        [ "$rc" -ne 0 ] || fail "sums-${style} unexpectedly succeeded"
        assert_contains "$out" "$expected_msg" "sums-${style}"
        assert_tmpdir_clean "$tmp_dir" "sums-${style}"
    done
    pass "rejects duplicate, missing and malformed SHA256SUMS entries"
}

# 11. Malicious archive entries (traversal, absolute, drive, symlink, hardlink, hardlink-bin, dup-member,
# dup-licence-file, dir-entry, unexpected, missing-bin)
test_malicious_archives() {
    for mode in traversal absolute drive symlink hardlink hardlink-bin dup-member dup-licence-file dir-entry extra missing-bin; do
        case_dir="${WORK_ROOT}/malicious-${mode}"
        rel_dir="${case_dir}/release"
        shim_dir="${case_dir}/shims"
        dest_dir="${case_dir}/bin"
        tmp_dir="${case_dir}/tmp"
        mkdir -p -- "$rel_dir" "$tmp_dir"
        make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

        archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
        build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "$mode"
        digest="$(file_sha256 "${rel_dir}/${archive}")"
        write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

        set +e
        out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
            CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
            sh "$INSTALLER" --install-dir "$dest_dir" 2>&1)"
        rc=$?
        set -e
        [ "$rc" -ne 0 ] || fail "malicious-${mode} unexpectedly succeeded"
        [ ! -e "${dest_dir}/close-control" ] || fail "malicious-${mode} installed binary"
        [ ! -e "${tmp_dir}/escape.txt" ] || fail "malicious-${mode} escaped temp dir"
        assert_tmpdir_clean "$tmp_dir" "malicious-${mode}"
    done
    pass "rejects path traversal, absolute path, drive path, symlink, hardlink, duplicate, extra entry and missing binary"
}

# 12. Preserves existing working binary if staged --version verification fails
test_preserves_existing_on_staged_version_mismatch() {
    case_dir="${WORK_ROOT}/staged-version-mismatch"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/bin"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$dest_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    printf '#!/usr/bin/env sh\nprintf "close-control 1.6.0\\n"\n' > "${dest_dir}/close-control"
    chmod -- 0755 "${dest_dir}/close-control"

    archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
    build_tar_fixture "${rel_dir}/${archive}" "close-control 9.9.9" "valid"
    digest="$(file_sha256 "${rel_dir}/${archive}")"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "$dest_dir" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "staged-version-mismatch unexpectedly succeeded"
    assert_contains "$out" "identity mismatch" "staged-version-mismatch"

    existing_ver="$("${dest_dir}/close-control" --version)"
    [ "$existing_ver" = "close-control 1.6.0" ] || fail "staged-version-mismatch clobbered existing binary"
    leftover_stage="$(find "$dest_dir" -name '.close-control.tmp.*' 2>/dev/null || true)"
    [ -z "$leftover_stage" ] || fail "staged-version-mismatch left staging file: ${leftover_stage}"
    assert_tmpdir_clean "$tmp_dir" "staged-version-mismatch"
    pass "preserves existing binary and cleans staging file when --version check fails"
}

# 13. Optional --verify-attestation invokes gh attestation verify and fails closed
test_verify_attestation() {
    case_dir="${WORK_ROOT}/attestation"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/bin"
    tmp_dir="${case_dir}/tmp"
    log_file="${case_dir}/gh.log"
    mkdir -p -- "$rel_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
    build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "valid"
    digest="$(file_sha256 "${rel_dir}/${archive}")"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

    cat > "${shim_dir}/gh" <<EOF
#!/bin/sh
printf '%s\n' "\$*" >> "${log_file}"
if [ -n "\${FAKE_GH_FAIL_SUBSTR:-}" ]; then
    case "\$*" in
        *"\${FAKE_GH_FAIL_SUBSTR}"*) exit 1 ;;
    esac
fi
exit "\${FAKE_GH_EXIT:-0}"
EOF
    chmod -- 0755 "${shim_dir}/gh"

    src_sha="1111111111111111111111111111111111111111"
    sig_sha="2222222222222222222222222222222222222222"

    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" FAKE_GH_EXIT=0 \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "$dest_dir" --verify-attestation \
            --source-digest "$src_sha" --signer-digest "$sig_sha" 2>&1)" \
        || fail "attestation-pass failed: ${out}"

    log_content="$(cat "$log_file")"
    assert_contains "$log_content" "attestation verify" "attestation-log"
    assert_contains "$log_content" "SHA256SUMS" "attestation-sums"
    assert_contains "$log_content" "$archive" "attestation-archive"
    assert_contains "$log_content" "--source-ref refs/tags/monthly-close-control-plane/v${PINNED_VERSION}" "attestation-ref"
    assert_contains "$log_content" "--signer-workflow ryanduguid/release-policy/.github/workflows/release-binary.yml" "attestation-workflow"
    assert_contains "$log_content" "--source-digest ${src_sha}" "attestation-source-digest"
    assert_contains "$log_content" "--signer-digest ${sig_sha}" "attestation-signer-digest"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" FAKE_GH_EXIT=1 \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "${case_dir}/bin-fail" --verify-attestation 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "attestation-fail unexpectedly succeeded"
    [ ! -e "${case_dir}/bin-fail/close-control" ] || fail "attestation-fail installed binary"
    assert_tmpdir_clean "$tmp_dir" "attestation-fail"

    # Succeed for SHA256SUMS, fail for the archive -> must fail closed and install nothing
    set +e
    out="$(PATH="${shim_dir}:${PATH}" TMPDIR="$tmp_dir" FAKE_GH_EXIT=0 FAKE_GH_FAIL_SUBSTR="$archive" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        sh "$INSTALLER" --install-dir "${case_dir}/bin-fail-archive" --verify-attestation 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "attestation-fail-archive unexpectedly succeeded"
    [ ! -e "${case_dir}/bin-fail-archive/close-control" ] || fail "attestation-fail-archive installed binary"
    assert_tmpdir_clean "$tmp_dir" "attestation-fail-archive"

    # --verify-attestation with gh absent from PATH fails closed
    no_gh_dir="${case_dir}/no-gh-path"
    mkdir -p -- "$no_gh_dir"
    sh_abs="$(type -P sh)"
    for tool in tr mkdir cp mv rm chmod mktemp tar gzip cat sed basename find sha256sum shasum; do
        tool_path="$(type -P "$tool" 2>/dev/null || true)"
        if [ -n "$tool_path" ] && [ -x "$tool_path" ]; then
            cat > "${no_gh_dir}/${tool}" <<EOF
#!${sh_abs}
exec "${tool_path}" "\$@"
EOF
            chmod -- 0755 "${no_gh_dir}/${tool}"
        fi
    done
    cp "${shim_dir}/uname" "${no_gh_dir}/uname"

    set +e
    out="$(PATH="${no_gh_dir}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        "$sh_abs" "$INSTALLER" --install-dir "${case_dir}/bin-nogh" --verify-attestation 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "attestation-no-gh unexpectedly succeeded"
    assert_contains "$out" "requires the GitHub CLI (gh)" "attestation-no-gh"
    assert_tmpdir_clean "$tmp_dir" "attestation-no-gh"
    pass "optional --verify-attestation passes expected pins and fails closed on error or missing gh"
}

# 14. Reject insecure/malformed base URLs (remote HTTP, localhost userinfo/host confusion, UNC file:////, query/fragment)
test_rejects_malicious_base_urls() {
    case_dir="${WORK_ROOT}/bad-base-urls"
    shim_dir="${case_dir}/shims"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    for bad_url in \
        "http://example.invalid/releases" \
        "http://localhost:@evil.example/x" \
        "http://localhost:8080@evil.example/x" \
        "http://localhost:/x" \
        "http://127.0.0.1:99999/x" \
        "http://localhost:08080/x" \
        "http://localhost:8080/x?a=1" \
        "http://localhost:8080/x#frag" \
        "https://" \
        "https://example.invalid/rel?a=1" \
        "https://example.invalid/rel#frag" \
        "https://user@example.invalid/rel" \
        "file://///evil-server/share" \
        "file:////evil-server/share" \
        "file:///"; do
        set +e
        out="$(PATH="${shim_dir}:${PATH}" \
            CLOSE_CONTROL_RELEASE_BASE_URL="$bad_url" \
            sh "$INSTALLER" --install-dir "${case_dir}/bin" 2>&1)"
        rc=$?
        set -e
        [ "$rc" -ne 0 ] || fail "bad-base-url '${bad_url}' unexpectedly succeeded"
    done
    pass "rejects insecure HTTP, localhost userinfo/host-confusion, query/fragment and UNC file://// base URLs"
}

# 15. Reject invalid digests, empty explicit flags, leading-dash and directory collision
test_rejects_invalid_flags_and_digests() {
    case_dir="${WORK_ROOT}/bad-flags"
    shim_dir="${case_dir}/shims"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    # Append literal newline via printf + X trick so trailing newline is preserved.
    nl_ver="$(printf '%s\nX' "$PINNED_VERSION")"
    nl_ver="${nl_ver%X}"
    nl_sha="$(printf '%040d\nX' 0)"
    nl_sha="${nl_sha%X}"

    for case_args in \
        "--install-dir=" \
        "--source-digest=" \
        "--signer-digest=" \
        "--source-digest=abc" \
        "--signer-digest=zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz" \
        "--install-dir=-leading-dash"; do
        set +e
        out="$(PATH="${shim_dir}:${PATH}" sh "$INSTALLER" "$case_args" 2>&1)"
        rc=$?
        set -e
        [ "$rc" -ne 0 ] || fail "bad-flag '${case_args}' unexpectedly succeeded"
    done

    set +e
    out="$(PATH="${shim_dir}:${PATH}" sh "$INSTALLER" --install-dir "" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "empty --install-dir unexpectedly succeeded"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" sh "$INSTALLER" --version "$nl_ver" --install-dir "${case_dir}/bin" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "trailing-newline version unexpectedly succeeded"

    set +e
    out="$(PATH="${shim_dir}:${PATH}" sh "$INSTALLER" --source-digest "$nl_sha" --install-dir "${case_dir}/bin" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "trailing-newline source-digest unexpectedly succeeded"

    pass "rejects empty explicit flags, invalid/trailing-newline digests and unsafe install dirs"
}

# 16. Duplicate members are refused on a PATH without sort or uniq
test_duplicate_refused_without_sort_uniq() {
    case_dir="${WORK_ROOT}/dup-restricted-path"
    rel_dir="${case_dir}/release"
    shim_dir="${case_dir}/shims"
    dest_dir="${case_dir}/bin"
    tmp_dir="${case_dir}/tmp"
    mkdir -p -- "$rel_dir" "$tmp_dir"
    make_fake_uname_dir "$shim_dir" "Linux" "x86_64"

    sh_abs="$(type -P sh)"
    for tool in tr mkdir cp mv rm chmod mktemp tar gzip cat sed basename find sha256sum shasum; do
        tool_path="$(type -P "$tool" 2>/dev/null || true)"
        if [ -n "$tool_path" ] && [ -x "$tool_path" ]; then
            cat > "${shim_dir}/${tool}" <<EOF
#!${sh_abs}
exec "${tool_path}" "\$@"
EOF
            chmod -- 0755 "${shim_dir}/${tool}"
        fi
    done

    archive="monthly-close-control-plane-${PINNED_VERSION}-x86_64-unknown-linux-musl.tar.gz"
    build_tar_fixture "${rel_dir}/${archive}" "close-control ${PINNED_VERSION}" "dup-licence-file"
    digest="$(file_sha256 "${rel_dir}/${archive}")"
    write_sums "${rel_dir}/SHA256SUMS" "$archive" "$digest" "lf"

    set +e
    out="$(PATH="${shim_dir}" TMPDIR="$tmp_dir" \
        CLOSE_CONTROL_RELEASE_BASE_URL="file://${rel_dir}" \
        "$sh_abs" "$INSTALLER" --install-dir "$dest_dir" 2>&1)"
    rc=$?
    set -e
    [ "$rc" -ne 0 ] || fail "dup-restricted-path unexpectedly succeeded: ${out}"
    assert_contains "$out" "Archive contains duplicate entries." "dup-restricted-path"
    [ ! -e "${dest_dir}/close-control" ] || fail "dup-restricted-path installed binary"
    assert_tmpdir_clean "$tmp_dir" "dup-restricted-path"
    pass "rejects a duplicate archive member on a PATH without sort or uniq"
}

test_default_version_sync
test_valid_install_linux_x86_64
test_spaces_crlf_darwin_arm64_shasum_fallback
test_remaining_unix_targets
test_invalid_versions
test_unsupported_os_and_arch
test_unavailable_release
test_corrupt_archive
test_hash_mismatch_preserves_existing
test_sha256sums_edge_cases
test_malicious_archives
test_preserves_existing_on_staged_version_mismatch
test_verify_attestation
test_rejects_malicious_base_urls
test_rejects_invalid_flags_and_digests
test_duplicate_refused_without_sort_uniq

printf 'All %d install.sh checks passed.\n' "$PASS_COUNT"
