#!/usr/bin/env bash
# Fetch and verify the pinned macOS arm64 native-lite runtime bundled inside
# the application (rust/crates/amdl-app/resources/native-lite).
#
# Run before `npm exec --package=@tauri-apps/cli@2 -- tauri build --bundles app`
# on a fresh checkout. The runtime is gitignored (68 MB unpacked) and pinned to
# the exact tag whose /key?format=aes128cbc protocol this project implements.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="${ROOT}/rust/crates/amdl-app/resources/native-lite"
SERVER="${DEST}/native-lite-server"
TAG="runtime-0bc770ff5288"
ASSET="native-runtime-darwin-arm64.zip"
RELEASE_URL="https://github.com/AMDL-Web/native-lite/releases/download/${TAG}"

c_url() { curl --noproxy '*' -fsSL --retry 2 "$@"; }
step() { printf '\n\033[1m▸ %s\033[0m\n' "$*"; }
ok()   { printf '  ✓ %s\n' "$*"; }
die()  { printf '  ✗ %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] || die "此运行时仅适用于 macOS arm64"

if [[ -x "$SERVER" ]] && (cd "$DEST" && shasum -a 256 -c SHA256SUMS >/dev/null 2>&1); then
  ok "已存在并校验通过：${DEST}（${TAG}），跳过下载"
  exit 0
fi

step "下载并校验 native-lite ${TAG}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
c_url -o "${tmp}/${ASSET}" "${RELEASE_URL}/${ASSET}"
c_url -o "${tmp}/${ASSET}.sha256" "${RELEASE_URL}/${ASSET}.sha256"
expected="$(awk '{print $1}' "${tmp}/${ASSET}.sha256")"
actual="$(shasum -a 256 "${tmp}/${ASSET}" | awk '{print $1}')"
[[ "$expected" == "$actual" ]] || die "SHA-256 校验失败（期望 $expected，实际 $actual）"
ok "压缩包 SHA-256 通过：${actual:0:16}…"

mkdir -p "$(dirname "$DEST")"
rm -rf "$DEST"
unzip -q -o "${tmp}/${ASSET}" -d "$(dirname "$DEST")"
[[ -d "${ROOT}/rust/crates/amdl-app/resources/native-runtime" ]] && \
  mv "${ROOT}/rust/crates/amdl-app/resources/native-runtime" "$DEST"
xattr -dr com.apple.quarantine "$DEST" 2>/dev/null || true
(cd "$DEST" && shasum -a 256 -c SHA256SUMS >/dev/null) || die "运行时文件校验失败"
[[ -x "$SERVER" ]] || die "未找到可执行原生服务：$SERVER"
ok "已解压并校验 ${DEST}"
