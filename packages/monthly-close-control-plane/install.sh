#!/usr/bin/env sh
# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

# Verified user-local installer for Monthly Close Controls (close-control).
# Downloads an explicit release tag and its SHA256SUMS manifest, verifies the
# archive digest in script code before inspecting and extracting close-control,
# and atomically installs into a user-local directory with no privilege
# escalation.

set -eu

DEFAULT_VERSION="1.6.1"
REPO="ryanduguid/accounting-review-pipeline"
TAG_PREFIX="monthly-close-control-plane"
ASSET_STEM="monthly-close-control-plane"
BINARY_NAME="close-control"
SIGNER_WORKFLOW="ryanduguid/release-policy/.github/workflows/release-binary.yml"

VERSION="$DEFAULT_VERSION"
INSTALL_DIR=""
VERIFY_ATTESTATION=0
SOURCE_DIGEST=""
SIGNER_DIGEST=""
BASE_URL_OVERRIDE="${CLOSE_CONTROL_RELEASE_BASE_URL:-}"
TMP_DIR=""
STAGE_PATH=""

die() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

usage() {
    cat <<EOF
Usage: install.sh [options]

Install the pinned close-control release binary into a user-local directory.

Options:
  --version <X.Y.Z>        Release version to install (default: ${DEFAULT_VERSION}; never 'latest')
  --install-dir <DIR>      Destination directory (default: \${HOME}/.local/bin)
  --verify-attestation     Verify GitHub build provenance attestations via gh before extraction
  --source-digest <SHA>    Optional 40-hex commit SHA pin for --verify-attestation
  --signer-digest <SHA>    Optional 40-hex release-policy workflow SHA pin for --verify-attestation
  -h, --help               Show this help text

Environment:
  CLOSE_CONTROL_RELEASE_BASE_URL
      Override the release download base URL for deterministic offline or
      mirror testing (https://, file:///, http://127.0.0.1 or http://localhost).
EOF
}

cleanup() {
    if [ -n "$STAGE_PATH" ] && [ -e "$STAGE_PATH" ]; then
        rm -f -- "$STAGE_PATH"
    fi
    if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
        rm -rf -- "$TMP_DIR"
    fi
}

validate_version() {
    v="$1"
    case "$v" in
        ''|*[!0-9.]*)
            die "Invalid version '${v}': expected strict MAJOR.MINOR.PATCH (for example ${DEFAULT_VERSION})."
            ;;
    esac
    old_ifs="$IFS"
    IFS='.'
    # shellcheck disable=SC2086
    set -- $v
    IFS="$old_ifs"
    if [ "$#" -ne 3 ]; then
        die "Invalid version '${v}': expected strict MAJOR.MINOR.PATCH."
    fi
    for part in "$1" "$2" "$3"; do
        case "$part" in
            ''|0[0-9]*)
                die "Invalid version '${v}': expected strict MAJOR.MINOR.PATCH without leading zeroes."
                ;;
        esac
    done
    case "$v" in
        *.)
            die "Invalid version '${v}': trailing dot is not permitted."
            ;;
    esac
}

validate_hex() {
    label="$1"
    value="$2"
    expected_len="$3"
    if [ "${#value}" -ne "$expected_len" ]; then
        die "Invalid ${label}: expected ${expected_len} hexadecimal characters."
    fi
    case "$value" in
        *[!0-9a-fA-F]*)
            die "Invalid ${label}: expected hexadecimal characters only."
            ;;
    esac
}

to_lower() {
    printf '%s' "$1" | tr 'A-F' 'a-f'
}

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --version)
                [ "$#" -ge 2 ] || die "--version requires a value."
                VERSION="$2"
                shift 2
                ;;
            --version=*)
                VERSION="${1#--version=}"
                shift
                ;;
            --install-dir)
                [ "$#" -ge 2 ] || die "--install-dir requires a value."
                INSTALL_DIR="$2"
                shift 2
                ;;
            --install-dir=*)
                INSTALL_DIR="${1#--install-dir=}"
                shift
                ;;
            --verify-attestation)
                VERIFY_ATTESTATION=1
                shift
                ;;
            --source-digest)
                [ "$#" -ge 2 ] || die "--source-digest requires a value."
                SOURCE_DIGEST="$2"
                shift 2
                ;;
            --source-digest=*)
                SOURCE_DIGEST="${1#--source-digest=}"
                shift
                ;;
            --signer-digest)
                [ "$#" -ge 2 ] || die "--signer-digest requires a value."
                SIGNER_DIGEST="$2"
                shift 2
                ;;
            --signer-digest=*)
                SIGNER_DIGEST="${1#--signer-digest=}"
                shift
                ;;
            -h|--help)
                usage
                exit 0
                ;;
            *)
                die "Unknown argument: $1"
                ;;
        esac
    done

    validate_version "$VERSION"
    if [ -n "$SOURCE_DIGEST" ]; then
        validate_hex "--source-digest" "$SOURCE_DIGEST" 40
        SOURCE_DIGEST="$(to_lower "$SOURCE_DIGEST")"
    fi
    if [ -n "$SIGNER_DIGEST" ]; then
        validate_hex "--signer-digest" "$SIGNER_DIGEST" 40
        SIGNER_DIGEST="$(to_lower "$SIGNER_DIGEST")"
    fi

    if [ -z "$INSTALL_DIR" ]; then
        if [ -z "${HOME:-}" ]; then
            die "HOME is not set; pass --install-dir <DIR>."
        fi
        INSTALL_DIR="${HOME%/}/.local/bin"
    fi
}

detect_target() {
    os_name="$(uname -s)"
    arch_name="$(uname -m)"

    case "$arch_name" in
        x86_64|amd64)
            arch_triple="x86_64"
            ;;
        aarch64|arm64)
            arch_triple="aarch64"
            ;;
        *)
            die "Unsupported architecture: ${arch_name}. Supported Unix architectures are x86_64 and aarch64/arm64."
            ;;
    esac

    case "$os_name" in
        Linux)
            TARGET="${arch_triple}-unknown-linux-musl"
            ;;
        Darwin)
            TARGET="${arch_triple}-apple-darwin"
            ;;
        MINGW*|MSYS*|CYGWIN*)
            die "Unsupported OS for install.sh: ${os_name}. Use install.ps1 on Windows."
            ;;
        *)
            die "Unsupported OS: ${os_name}. Supported Unix systems are Linux and macOS."
            ;;
    esac
}

resolve_base_url() {
    if [ -z "$BASE_URL_OVERRIDE" ]; then
        BASE_URL="https://github.com/${REPO}/releases/download/${TAG_PREFIX}/v${VERSION}"
        return
    fi

    cr="$(printf '\r')"
    nl="$(printf '\nX')"
    nl="${nl%X}"
    case "$BASE_URL_OVERRIDE" in
        -*|*"$cr"*|*"$nl"*)
            die "Invalid CLOSE_CONTROL_RELEASE_BASE_URL."
            ;;
        https://*|file:///*|http://127.0.0.1:*|http://localhost:*)
            BASE_URL="${BASE_URL_OVERRIDE%/}"
            ;;
        *)
            die "Unsupported CLOSE_CONTROL_RELEASE_BASE_URL scheme or host: only https://, file:///, http://127.0.0.1:<port> and http://localhost:<port> are allowed."
            ;;
    esac
}

download_file() {
    url="$1"
    dest="$2"

    case "$url" in
        file:///*)
            src_path="${url#file://}"
            [ -f "$src_path" ] || die "Release asset not found at ${url}."
            cp -- "$src_path" "$dest" || die "Failed to copy ${url}."
            ;;
        https://*)
            if command -v curl >/dev/null 2>&1; then
                curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --output "$dest" "$url" \
                    || die "Failed to download ${url}."
            elif command -v wget >/dev/null 2>&1; then
                wget --https-only -q -O "$dest" "$url" \
                    || die "Failed to download ${url}."
            else
                die "Neither curl nor wget is available to download release assets."
            fi
            ;;
        http://127.0.0.1:*|http://localhost:*)
            if command -v curl >/dev/null 2>&1; then
                curl --proto '=http' --proto-redir '=http' -fsSL --output "$dest" "$url" \
                    || die "Failed to download ${url}."
            elif command -v wget >/dev/null 2>&1; then
                wget -q -O "$dest" "$url" \
                    || die "Failed to download ${url}."
            else
                die "Neither curl nor wget is available to download release assets."
            fi
            ;;
        *)
            die "Refusing to download from unsupported URL: ${url}"
            ;;
    esac

    [ -s "$dest" ] || die "Downloaded file is empty: ${url}"
}

compute_sha256() {
    file_path="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        digest_line="$(sha256sum -- "$file_path")" || die "sha256sum failed for ${file_path}."
    elif command -v shasum >/dev/null 2>&1; then
        digest_line="$(shasum -a 256 -- "$file_path")" || die "shasum failed for ${file_path}."
    else
        die "Neither sha256sum nor shasum is available to verify SHA-256 digests."
    fi
    digest="${digest_line%% *}"
    validate_hex "computed SHA-256 digest" "$digest" 64
    to_lower "$digest"
}

verify_checksum() {
    sums_path="$1"
    archive_path="$2"
    expected_name="$3"

    cr="$(printf '\r')"
    match_count=0
    expected_hash=""

    while IFS= read -r raw_line || [ -n "$raw_line" ]; do
        line="${raw_line%"$cr"}"
        if [ -z "$line" ]; then
            continue
        fi

        hash="${line%% *}"
        if [ "$hash" = "$line" ]; then
            die "Malformed SHA256SUMS entry."
        fi
        rest="${line#* }"
        case "$rest" in
            ' '*)
                entry_name="${rest# }"
                ;;
            '*'*)
                entry_name="${rest#\*}"
                ;;
            *)
                die "Malformed SHA256SUMS separator."
                ;;
        esac

        validate_hex "SHA256SUMS digest" "$hash" 64
        if [ -z "$entry_name" ]; then
            die "Malformed SHA256SUMS entry: empty filename."
        fi

        if [ "$entry_name" = "$expected_name" ]; then
            match_count=$((match_count + 1))
            expected_hash="$(to_lower "$hash")"
        fi
    done < "$sums_path"

    if [ "$match_count" -eq 0 ]; then
        die "Archive '${expected_name}' was not found in SHA256SUMS."
    fi
    if [ "$match_count" -ne 1 ]; then
        die "Archive '${expected_name}' appears ${match_count} times in SHA256SUMS; refusing ambiguous manifest."
    fi

    actual_hash="$(compute_sha256 "$archive_path")"
    if [ "$actual_hash" != "$expected_hash" ]; then
        die "SHA-256 mismatch for '${expected_name}': expected ${expected_hash}, got ${actual_hash}."
    fi
}

verify_attestations() {
    sums_path="$1"
    archive_path="$2"
    tag="${TAG_PREFIX}/v${VERSION}"

    command -v gh >/dev/null 2>&1 || die "--verify-attestation requires the GitHub CLI (gh)."

    for target_file in "$sums_path" "$archive_path"; do
        set -- attestation verify "$target_file" \
            --repo "$REPO" \
            --source-ref "refs/tags/${tag}" \
            --signer-workflow "$SIGNER_WORKFLOW"
        if [ -n "$SOURCE_DIGEST" ]; then
            set -- "$@" --source-digest "$SOURCE_DIGEST"
        fi
        if [ -n "$SIGNER_DIGEST" ]; then
            set -- "$@" --signer-digest "$SIGNER_DIGEST"
        fi
        gh "$@" || die "GitHub attestation verification failed for $(basename -- "$target_file")."
    done
}

inspect_and_extract() {
    archive_path="$1"
    extract_dir="$2"
    list_file="$TMP_DIR/tar-list.txt"
    verbose_file="$TMP_DIR/tar-verbose.txt"

    tar -tzf "$archive_path" > "$list_file" 2>/dev/null \
        || die "Archive is corrupt or unreadable: ${archive_path}"
    tar -tvzf "$archive_path" > "$verbose_file" 2>/dev/null \
        || die "Failed to inspect archive metadata: ${archive_path}"

    list_count=0
    binary_count=0
    license_count=0
    notice_count=0
    readme_count=0
    cr="$(printf '\r')"

    while IFS= read -r member || [ -n "$member" ]; do
        list_count=$((list_count + 1))
        case "$member" in
            ''|/*|\\*|*\\*|[A-Za-z]:*|*"$cr"*|..|../*|*/..|*/../*)
                die "Unsafe archive member path rejected: ${member}"
                ;;
            "$BINARY_NAME")
                binary_count=$((binary_count + 1))
                ;;
            LICENSE)
                license_count=$((license_count + 1))
                ;;
            NOTICE)
                notice_count=$((notice_count + 1))
                ;;
            README.md)
                readme_count=$((readme_count + 1))
                ;;
            *)
                die "Unexpected archive member rejected: ${member}"
                ;;
        esac
    done < "$list_file"

    if [ "$list_count" -eq 0 ]; then
        die "Archive contains no entries."
    fi
    if [ "$binary_count" -ne 1 ]; then
        die "Archive must contain exactly 1 '${BINARY_NAME}' entry (found ${binary_count})."
    fi
    if [ "$license_count" -gt 1 ] || [ "$notice_count" -gt 1 ] || [ "$readme_count" -gt 1 ]; then
        die "Archive contains duplicate entries."
    fi

    verbose_count=0
    while IFS= read -r meta_line || [ -n "$meta_line" ]; do
        verbose_count=$((verbose_count + 1))
        case "$meta_line" in
            -*)
                ;;
            *)
                die "Non-regular archive member rejected (symlink, hardlink, directory or special file): ${meta_line}"
                ;;
        esac
    done < "$verbose_file"

    if [ "$verbose_count" -ne "$list_count" ]; then
        die "Archive entry listing mismatch; refusing extraction."
    fi

    mkdir -p -- "$extract_dir"
    tar -xzf "$archive_path" -C "$extract_dir" "$BINARY_NAME" \
        || die "Failed to extract ${BINARY_NAME} from archive."

    extracted_bin="${extract_dir}/${BINARY_NAME}"
    if [ -L "$extracted_bin" ] || [ ! -f "$extracted_bin" ]; then
        die "Extracted ${BINARY_NAME} is missing or not a regular file."
    fi
}

verify_binary_version() {
    bin_path="$1"
    expected_output="${BINARY_NAME} ${VERSION}"
    cr="$(printf '\r')"
    actual_output="$("$bin_path" --version 2>&1)" \
        || die "Installed binary verification failed (${bin_path} --version exited non-zero)."
    actual_output="${actual_output%"$cr"}"
    if [ "$actual_output" != "$expected_output" ]; then
        die "Installed binary identity mismatch: expected '${expected_output}', got '${actual_output}'."
    fi
}

install_binary() {
    extracted_bin="$1"
    dest_dir="${INSTALL_DIR%/}"
    [ -n "$dest_dir" ] || dest_dir="/"
    dest_bin="${dest_dir}/${BINARY_NAME}"

    mkdir -p -- "$dest_dir" || die "Failed to create install directory: ${dest_dir}"
    [ -d "$dest_dir" ] || die "Install destination is not a directory: ${dest_dir}"
    [ -w "$dest_dir" ] || die "Install directory is not writable: ${dest_dir}"

    STAGE_PATH="$(mktemp "${dest_dir}/.${BINARY_NAME}.tmp.XXXXXX")" \
        || die "Failed to create staging file in ${dest_dir}."
    cp -- "$extracted_bin" "$STAGE_PATH" || die "Failed to stage ${BINARY_NAME}."
    chmod 0755 -- "$STAGE_PATH" || die "Failed to set executable mode on staged ${BINARY_NAME}."

    verify_binary_version "$STAGE_PATH"

    mv -f -- "$STAGE_PATH" "$dest_bin" || die "Failed to atomically install ${dest_bin}."
    STAGE_PATH=""

    verify_binary_version "$dest_bin"

    printf 'Installed %s %s to %s\n' "$BINARY_NAME" "$VERSION" "$dest_bin"
    case ":${PATH:-}:" in
        *":${dest_dir}:"*)
            ;;
        *)
            printf 'Note: %s is not on your PATH. Add it to your shell profile to run %s directly.\n' "$dest_dir" "$BINARY_NAME"
            ;;
    esac
}

main() {
    parse_args "$@"
    detect_target
    resolve_base_url

    archive_name="${ASSET_STEM}-${VERSION}-${TARGET}.tar.gz"

    umask 077
    tmp_root="${TMPDIR:-/tmp}"
    tmp_root="${tmp_root%/}"
    TMP_DIR="$(mktemp -d "${tmp_root}/close-control-install.XXXXXX")" \
        || die "Failed to create temporary working directory."

    trap cleanup EXIT
    trap 'cleanup; exit 129' HUP
    trap 'cleanup; exit 130' INT
    trap 'cleanup; exit 143' TERM

    sums_path="${TMP_DIR}/SHA256SUMS"
    archive_path="${TMP_DIR}/${archive_name}"
    extract_dir="${TMP_DIR}/extract"

    download_file "${BASE_URL}/SHA256SUMS" "$sums_path"
    download_file "${BASE_URL}/${archive_name}" "$archive_path"

    verify_checksum "$sums_path" "$archive_path" "$archive_name"

    if [ "$VERIFY_ATTESTATION" -eq 1 ]; then
        verify_attestations "$sums_path" "$archive_path"
    fi

    inspect_and_extract "$archive_path" "$extract_dir"
    install_binary "${extract_dir}/${BINARY_NAME}"
}

main "$@"
