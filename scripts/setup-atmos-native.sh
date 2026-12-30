#!/usr/bin/env bash
# macOS native Atmos (FairPlay dual-key) setup for Apple Music Downloader.
#
# Uses AMDL-Web/native-lite: loads Apple Music's Android arm64 libraries inside
# a macOS host process (no Docker, Linux VM, QEMU or chroot) and exposes a
# loopback HTTP API. /key?format=aes128cbc returns a self-verified AES-128-CBC
# (key, iv) pair so the downloader decrypts Atmos/ALAC locally with hardware AES.
#
# Usage:
#   bash scripts/setup-atmos-native.sh [install|login|start|stop|status|uninstall]

set -euo pipefail

CMD="${1:-install}"
HOME_DIR="${HOME}"
BASE="${HOME_DIR}/.amdl-native"
RUNTIME_DIR="${BASE}/native-runtime"
SERVER="${RUNTIME_DIR}/native-lite-server"
SESSION_DIR="${BASE}/session"
PORT=12340
BASE_URL="http://127.0.0.1:${PORT}"
TAG="runtime-0bc770ff5288"
ASSET="native-runtime-darwin-arm64.zip"
RELEASE_URL="https://github.com/AMDL-Web/native-lite/releases/download/${TAG}"
AGENT_LABEL="com.amdl.native-lite"
AGENT_PLIST="${HOME_DIR}/Library/LaunchAgents/${AGENT_LABEL}.plist"
APP_SETTINGS="${HOME_DIR}/Library/Application Support/AppleMusicDownloader/settings.json"
LOG_FILE="${BASE}/native-lite.log"

c_url() { curl --noproxy '*' -fsSL --retry 2 "$@"; }
step() { printf '\n\033[1m▸ %s\033[0m\n' "$*"; }
ok()   { printf '  ✓ %s\n' "$*"; }
warn() { printf '  ! %s\n' "$*" >&2; }
die()  { printf '  ✗ %s\n' "$*" >&2; exit 1; }

require_mac_arm64() {
  [[ "$(uname -s)" == "Darwin" ]] || die "此脚本仅用于 macOS"
  [[ "$(uname -m)" == "arm64" ]] || die "macOS 原生方案需要 Apple Silicon (arm64)；Intel Mac 请使用 scripts/setup-atmos-wrapper.sh"
}

http_json() {
  c_url --max-time 3 "${BASE_URL}$1" 2>/dev/null || true
}

install_runtime() {
  step "1/5 检查环境"
  require_mac_arm64
  mkdir -p "$BASE" "$SESSION_DIR"
  chmod 700 "$SESSION_DIR"
  ok "macOS arm64 · $BASE"

  step "2/5 下载并校验 native-lite ${TAG}"
  local tmp
  tmp="$(mktemp -d)"
  c_url -o "${tmp}/${ASSET}" "${RELEASE_URL}/${ASSET}"
  c_url -o "${tmp}/${ASSET}.sha256" "${RELEASE_URL}/${ASSET}.sha256"
  local expected actual
  expected="$(awk '{print $1}' "${tmp}/${ASSET}.sha256")"
  actual="$(shasum -a 256 "${tmp}/${ASSET}" | awk '{print $1}')"
  [[ "$expected" == "$actual" ]] || die "SHA-256 校验失败（期望 $expected，实际 $actual）"
  ok "SHA-256 校验通过：${actual:0:16}…"

  if [[ -f "$SERVER" ]] && shasum -a 256 -c "${RUNTIME_DIR}/SHA256SUMS" >/dev/null 2>&1; then
    ok "已安装相同的原生运行时，跳过解压"
  else
    rm -rf "$RUNTIME_DIR"
    unzip -q -o "${tmp}/${ASSET}" -d "$BASE"
    xattr -dr com.apple.quarantine "$RUNTIME_DIR" 2>/dev/null || true
    (cd "$RUNTIME_DIR" && shasum -a 256 -c SHA256SUMS >/dev/null) || die "运行时文件校验失败"
    ok "已解压并校验 ${RUNTIME_DIR}"
  fi
  rm -rf "$tmp"
  [[ -x "$SERVER" ]] || die "未找到可执行原生服务：$SERVER"
}

do_login() {
  require_mac_arm64
  [[ -x "$SERVER" ]] || die "原生运行时尚未安装，请先运行 install"
  mkdir -p "$SESSION_DIR"
  chmod 700 "$SESSION_DIR"
  step "Apple ID 登录（仅发送本机，密码不回显、不落盘）"
  "$SERVER" --base-dir "$SESSION_DIR" --login
  ok "Apple ID 会话已保存到 ${SESSION_DIR}"
}

save_app_settings() {
  python3 - "$APP_SETTINGS" "$BASE_URL" <<'PY'
import json, os, sys, tempfile
path, url = sys.argv[1], sys.argv[2]
os.makedirs(os.path.dirname(path), exist_ok=True)
try:
    with open(path, "r", encoding="utf-8") as f:
        doc = json.load(f)
    if not isinstance(doc, dict):
        doc = {}
except Exception:
    doc = {}
doc["native_lite_enabled"] = True
doc["native_lite_url"] = url
fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".settings-")
try:
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(doc, f, ensure_ascii=False, indent=2)
    os.replace(tmp, path)
except Exception:
    if os.path.exists(tmp):
        os.unlink(tmp)
    raise
PY
  ok "已写入软件设置：native_lite_url=${BASE_URL}"
}

write_agent_plist() {
  mkdir -p "$(dirname "$AGENT_PLIST")"
  cat > "$AGENT_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>${AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${SERVER}</string>
    <string>--base-dir</string><string>${SESSION_DIR}</string>
    <string>--host</string><string>127.0.0.1</string>
    <string>--port</string><string>${PORT}</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>${LOG_FILE}</string>
  <key>StandardErrorPath</key><string>${LOG_FILE}</string>
</dict>
</plist>
PLIST
}

do_start() {
  [[ -x "$SERVER" ]] || die "原生运行时尚未安装，请先运行 install"
  mkdir -p "$SESSION_DIR"
  chmod 700 "$SESSION_DIR"
  if [[ ! -f "${SESSION_DIR}/MUSIC_TOKEN" && ! -f "${SESSION_DIR}/token_cache.json" ]]; then
    die "Apple ID 尚未登录，原生服务无法启动；请先运行 bash scripts/setup-atmos-native.sh login"
  fi
  step "3/5 启动后台常驻服务（launchd，${BASE_URL}）"
  write_agent_plist
  launchctl bootout "gui/$(id -u)" "$AGENT_PLIST" >/dev/null 2>&1 || true
  if ! launchctl bootstrap "gui/$(id -u)" "$AGENT_PLIST" 2>/dev/null; then
    launchctl load -w "$AGENT_PLIST" >/dev/null 2>&1 || die "launchd 加载失败，请查看 ${LOG_FILE}"
  fi
  local i
  for i in $(seq 1 40); do
    if [[ "$(http_json /status)" == *'"code":0'* ]]; then
      ok "原生服务已启动"
      save_app_settings
      return 0
    fi
    sleep 0.5
  done
  die "服务未能在 20 秒内就绪，请查看 ${LOG_FILE}"
}

do_status() {
  local status token
  status="$(http_json /status)"
  token="$(http_json /token)"
  if [[ -z "$status" ]]; then
    echo "原生服务：未运行（${BASE_URL}）"
    return 1
  fi
  echo "原生服务：运行中（${BASE_URL}）"
  echo "状态：${status}"
  if [[ "$token" == *'"music_token"'* ]]; then
    echo "Apple ID：已登录"
  else
    echo "Apple ID：未登录（运行 bash scripts/setup-atmos-native.sh login）"
  fi
  if [[ "$status" == *'"aes128cbc"'* ]]; then
    echo "FairPlay 密钥：aes128cbc 可用"
  fi
}

case "$CMD" in
  install)
    install_runtime
    if [[ ! -f "${SESSION_DIR}/MUSIC_TOKEN" && ! -f "${SESSION_DIR}/token_cache.json" ]]; then
      do_login
    else
      ok "检测到已保存的 Apple ID 会话，跳过登录"
    fi
    do_start
    step "4/5 验证连接"
    do_status
    step "5/5 完成"
    echo "现在可在软件「设置 → Dolby Atmos 原版 · macOS 原生」点「检测连接」，看到 ✓ 已就绪 后选择 Atmos 下载。"
    ;;
  login) do_login ;;
  start) do_start ;;
  stop)
    launchctl bootout "gui/$(id -u)" "$AGENT_PLIST" >/dev/null 2>&1 || launchctl unload -w "$AGENT_PLIST" >/dev/null 2>&1 || true
    ok "已停止原生服务"
    ;;
  status) do_status ;;
  uninstall)
    launchctl bootout "gui/$(id -u)" "$AGENT_PLIST" >/dev/null 2>&1 || launchctl unload -w "$AGENT_PLIST" >/dev/null 2>&1 || true
    rm -f "$AGENT_PLIST"
    warn "会话与运行时保留在 ${BASE}；如需彻底删除请手动移除该目录"
    ;;
  *) die "未知命令：$CMD（可用：install|login|start|stop|status|uninstall）" ;;
esac
