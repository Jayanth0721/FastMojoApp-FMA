#!/usr/bin/env bash
# Fetch Apache-2.0 prebuilt PDFium binaries from bblanchon/pdfium-binaries for
# Android arm64-v8a packaging or host unit/parity tests (linux-x64 / win-x64).
#
# Strict rule: NEVER commit downloaded .so / .dll / .tgz binaries to git.
#
# Usage:
#   ./build_pdfium_android.sh                  # android-arm64 -> android/app/src/main/jniLibs/arm64-v8a/libpdfium.so
#   ./build_pdfium_android.sh --host linux-x64 # linux-x64     -> .tools/pdfium/
#   ./build_pdfium_android.sh --host win-x64   # win-x64       -> .tools/pdfium/
#
# Optional env vars:
#   PDFIUM_VERSION=chromium/8206 (pinned default)
#   PDFIUM_SHA256=...            (required only when overriding PDFIUM_VERSION)
#   OUT_DIR=...                  (override android-arm64 destination dir)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PDFIUM_VERSION="${PDFIUM_VERSION:-chromium/8206}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/android/app/src/main/jniLibs/arm64-v8a}"
TOOLS_DIR="${REPO_ROOT}/.tools/pdfium"

MODE="android-arm64"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --android)
      MODE="android-arm64"
      shift
      ;;
    --host)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --host requires linux-x64 or win-x64" >&2
        exit 1
      fi
      MODE="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,15p' "$0"
      exit 0
      ;;
    *)
      echo "ERROR: Unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

case "${MODE}" in
  android-arm64)
    ASSET="pdfium-android-arm64.tgz"
    PINNED_SHA256="d8112248d71d55a8a6d95377ae3fb9a683fdc795f29577d41c11fc6d9646ff9f"
    ;;
  linux-x64)
    ASSET="pdfium-linux-x64.tgz"
    PINNED_SHA256="d9a0530e58ba813240eb699ad47c1c699e4dd6f967941b4a76ca1e9e61f38d89"
    ;;
  win-x64)
    ASSET="pdfium-win-x64.tgz"
    PINNED_SHA256="6b24b1d1247e2471ef90042546ec8500bffc3d6948b03c367bc148e87dd45489"
    ;;
  *)
    echo "ERROR: Unsupported target '${MODE}'. Use android-arm64, --host linux-x64, or --host win-x64." >&2
    exit 1
    ;;
esac

if [[ "${PDFIUM_VERSION}" == "chromium/8206" ]]; then
  EXPECTED_SHA256="${PDFIUM_SHA256:-${PINNED_SHA256}}"
else
  EXPECTED_SHA256="${PDFIUM_SHA256:-}"
fi
if [[ -z "${EXPECTED_SHA256}" ]]; then
  echo "ERROR: PDFIUM_SHA256 must be set when overriding PDFIUM_VERSION (${PDFIUM_VERSION})." >&2
  exit 1
fi
if [[ "${PDFIUM_VERSION}" == "latest" ]]; then
  echo "ERROR: Unpinned PDFIUM_VERSION=latest is disallowed; pin a release tag and PDFIUM_SHA256." >&2
  exit 1
fi
DOWNLOAD_URL="https://github.com/bblanchon/pdfium-binaries/releases/download/${PDFIUM_VERSION}/${ASSET}"

verify_sha256() {
  local file_path="$1"
  local expected="$2"
  local actual=""
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "${file_path}" | awk '{print tolower($1)}')"
  else
    actual="$(python3 -c 'import hashlib,sys; h=hashlib.sha256(); f=open(sys.argv[1],"rb"); [h.update(c) for c in iter(lambda:f.read(65536), b"")]; print(h.hexdigest())' "${file_path}")"
  fi
  local exp_lc
  exp_lc="$(printf '%s' "${expected}" | tr '[:upper:]' '[:lower:]')"
  if [[ "${actual}" != "${exp_lc}" ]]; then
    echo "ERROR: SHA-256 mismatch for ${file_path}: expected ${exp_lc}, got ${actual}" >&2
    exit 1
  fi
  echo "OK: Verified SHA-256 (${actual}) for ${file_path}"
}

verify_16kb_elf_alignment() {
  local so_path="$1"
  local readelf_bin=""
  if command -v llvm-readelf >/dev/null 2>&1; then
    readelf_bin="llvm-readelf"
  elif [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
    local ndk_re
    ndk_re="$(find "${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt" -maxdepth 3 -name llvm-readelf -type f 2>/dev/null | head -n 1 || true)"
    if [[ -n "${ndk_re}" && -x "${ndk_re}" ]]; then
      readelf_bin="${ndk_re}"
    fi
  fi
  if [[ -z "${readelf_bin}" ]] && command -v readelf >/dev/null 2>&1; then
    readelf_bin="readelf"
  fi

  python3 - "${so_path}" "${readelf_bin}" <<'PY'
import struct
import subprocess
import sys

so_path = sys.argv[1]
readelf_bin = sys.argv[2]

if readelf_bin:
    out = subprocess.check_output([readelf_bin, "-lW", so_path], text=True)
    loads = [line for line in out.splitlines() if line.strip().startswith("LOAD")]
    if not loads:
        raise SystemExit(f"ERROR: No PT_LOAD segments found in {so_path}")
    for line in loads:
        align = int(line.split()[-1], 16)
        if align < 0x4000 or align % 0x4000 != 0:
            raise SystemExit(f"ERROR: Unaligned PT_LOAD ({hex(align)}): {line}")
    print(f"OK: {len(loads)} PT_LOAD segments aligned >= 16 KB ({so_path})")
else:
    # Pure-Python ELF64 fallback (no gawk/strtonum dependency).
    with open(so_path, "rb") as fh:
        ehdr = fh.read(64)
        if ehdr[:4] != b"\x7fELF" or ehdr[4] != 2:
            raise SystemExit(f"ERROR: {so_path} is not a valid 64-bit ELF binary")
        endian = "<" if ehdr[5] == 1 else ">"
        e_phoff = struct.unpack(endian + "Q", ehdr[32:40])[0]
        e_phentsize, e_phnum = struct.unpack(endian + "HH", ehdr[54:58])
        loads = 0
        for idx in range(e_phnum):
            fh.seek(e_phoff + idx * e_phentsize)
            ph = fh.read(e_phentsize)
            p_type = struct.unpack(endian + "I", ph[0:4])[0]
            if p_type == 1:  # PT_LOAD
                p_align = struct.unpack(endian + "Q", ph[48:56])[0]
                if p_align < 0x4000 or p_align % 0x4000 != 0:
                    raise SystemExit(f"ERROR: Unaligned PT_LOAD #{idx} ({hex(p_align)}) in {so_path}")
                loads += 1
        if loads == 0:
            raise SystemExit(f"ERROR: No PT_LOAD segments found in {so_path}")
        print(f"OK: {loads} PT_LOAD segments aligned >= 16 KB ({so_path})")
PY
}

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/fastmojo-pdfium.XXXXXX")"
trap 'rm -rf "${STAGE_DIR}"' EXIT

TARBALL="${STAGE_DIR}/${ASSET}"
echo "Downloading ${DOWNLOAD_URL}..."
curl -fsSL "${DOWNLOAD_URL}" -o "${TARBALL}"
verify_sha256 "${TARBALL}" "${EXPECTED_SHA256}"

if [[ "${MODE}" == "android-arm64" ]]; then
  EXTRACT_DIR="${STAGE_DIR}/extract"
  mkdir -p "${EXTRACT_DIR}" "${OUT_DIR}"
  tar -xzf "${TARBALL}" -C "${EXTRACT_DIR}"
  if [[ ! -f "${EXTRACT_DIR}/lib/libpdfium.so" ]]; then
    echo "ERROR: lib/libpdfium.so missing inside ${ASSET}" >&2
    exit 1
  fi
  cp "${EXTRACT_DIR}/lib/libpdfium.so" "${OUT_DIR}/libpdfium.so"
  chmod 0755 "${OUT_DIR}/libpdfium.so"

  verify_16kb_elf_alignment "${OUT_DIR}/libpdfium.so"

  # Strip optional debug symbols if llvm-strip is available, then re-verify 16 KB alignment.
  STRIP_BIN=""
  if command -v llvm-strip >/dev/null 2>&1; then
    STRIP_BIN="llvm-strip"
  elif [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
    ndk_strip="$(find "${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt" -maxdepth 3 -name llvm-strip -type f 2>/dev/null | head -n 1 || true)"
    if [[ -n "${ndk_strip}" && -x "${ndk_strip}" ]]; then
      STRIP_BIN="${ndk_strip}"
    fi
  fi
  if [[ -n "${STRIP_BIN}" ]]; then
    "${STRIP_BIN}" --strip-unneeded "${OUT_DIR}/libpdfium.so" || true
    verify_16kb_elf_alignment "${OUT_DIR}/libpdfium.so"
  fi

  ls -lh "${OUT_DIR}/libpdfium.so"
else
  mkdir -p "${TOOLS_DIR}"
  tar -xzf "${TARBALL}" -C "${TOOLS_DIR}"
  if [[ "${MODE}" == "linux-x64" ]]; then
    test -f "${TOOLS_DIR}/lib/libpdfium.so"
    ls -lh "${TOOLS_DIR}/lib/libpdfium.so"
  else
    test -f "${TOOLS_DIR}/bin/pdfium.dll"
    ls -lh "${TOOLS_DIR}/bin/pdfium.dll"
  fi
fi
