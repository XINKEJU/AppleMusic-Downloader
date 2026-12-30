#!/usr/bin/env bash
# 一步步把本机配好，使 Apple Music Downloader 能下载 Dolby Atmos / ALAC 原版。
#
# 前置（必须用户自行提供）：
#   1. Docker Desktop（macOS）——没有则脚本会提示安装命令
#   2. 合法取得的 Apple Music for Android 3.6.0-beta build 1109 安装包（.apk / .apkm）
#   3. Apple ID 与密码 / 两步验证码（仅在交互时发送给本机 wrapper，不落盘）
#
# 用法：
#   bash scripts/setup-atmos-wrapper.sh [path/to/AppleMusic-build-1109.apk]
#   AMDL_WRAPPER_DIR=/path/to/wrapper-v2 bash scripts/setup-atmos-wrapper.sh ...

set -euo pipefail

WRAPPER_DIR="${AMDL_WRAPPER_DIR:-$HOME/.amdl-wrapper-v2}"
HTTP_PORT="${AMDL_WRAPPER_HTTP_PORT:-8080}"
DECRYPT_PORT="${AMDL_WRAPPER_DECRYPT_PORT:-10020}"
WRAPPER_TAG="0.0.2"
WRAPPER_URL="http://127.0.0.1:${HTTP_PORT}"

step() { printf '\n\033[1;34m==> %s\033[0m\n' "$*"; }
ok()   { printf '\033[1;32m✓ %s\033[0m\n' "$*"; }
warn() { printf '\033[1;33m! %s\033[0m\n' "$*"; }
die()  { printf '\033[1;31m✗ %s\033[0m\n' "$*" >&2; exit 1; }

step "1/7 检查 Docker"
if ! command -v docker >/dev/null 2>&1; then
  echo "本机尚未安装 Docker Desktop。请先执行："
  echo "  brew install --cask docker-desktop"
  echo "然后打开 Docker.app，等待菜单栏鲸鱼图标稳定后重新运行本脚本。"
  exit 1
fi
if ! docker info >/dev/null 2>&1; then
  echo "Docker 守护进程未运行。请打开 Docker.app 后重新运行本脚本。"
  exit 1
fi
ok "Docker 可用"
for c in jq unzip; do
  if ! command -v "$c" >/dev/null 2>&1; then
    die "缺少命令行工具 $c，请先执行：brew install $c"
  fi
done

step "2/7 获取 wrapper-v2 ${WRAPPER_TAG}（与本项目解密协议一致）"
if [[ -f "$WRAPPER_DIR/compose.yaml" ]]; then
  ok "已存在 $WRAPPER_DIR"
else
  mkdir -p "$(dirname "$WRAPPER_DIR")"
  tmp="$(mktemp -d)"
  if git clone --depth 1 --branch "$WRAPPER_TAG" \
      https://github.com/glomatico/wrapper-v2.git "$tmp/wrapper-v2"; then
    mv "$tmp/wrapper-v2" "$WRAPPER_DIR"
  else
    warn "git clone 失败，改用源码归档"
    curl -fL --retry 2 -o "$tmp/src.tar.gz" \
      "https://github.com/glomatico/wrapper-v2/archive/refs/tags/${WRAPPER_TAG}.tar.gz"
    tar -xzf "$tmp/src.tar.gz" -C "$tmp"
    mv "$tmp/wrapper-v2-${WRAPPER_TAG}" "$WRAPPER_DIR"
  fi
  rm -rf "$tmp"
  ok "已检出 $WRAPPER_DIR（tag ${WRAPPER_TAG}）"
fi
cd "$WRAPPER_DIR"

step "3/7 定位 Apple Music Android 3.6.0-beta build 1109 安装包"
APK_PATH="${1:-}"
if [[ -z "$APK_PATH" ]]; then
  for candidate in "$WRAPPER_DIR/apple-music.apk" "$WRAPPER_DIR/apple-music.apkm"; do
    [[ -f "$candidate" ]] && APK_PATH="$candidate" && break
  done
fi
if [[ -z "$APK_PATH" || ! -f "$APK_PATH" ]]; then
  echo "缺少必需的安装包。请把你合法取得的 3.6.0-beta build 1109 安装包放到："
  echo "  $WRAPPER_DIR/apple-music.apk"
  echo "或把路径作为本脚本的第一个参数传入，然后重新运行。"
  echo "（上游仓库不分发、不提供 Apple 二进制下载链接）"
  exit 1
fi
ok "安装包：$APK_PATH"

case "$(uname -m)" in
  arm64|aarch64) TARGET_ARCH="arm64-v8a"; RUNTIME_PLATFORM="linux/arm64" ;;
  x86_64)        TARGET_ARCH="x86_64";    RUNTIME_PLATFORM="linux/amd64" ;;
  *) die "不支持的 CPU 架构：$(uname -m)" ;;
esac
ok "目标架构：$TARGET_ARCH（$RUNTIME_PLATFORM）"

step "4/7 提取并校验 Apple 原生库"
bash tools/extract-libs.sh --bundle "$APK_PATH" --arch "$TARGET_ARCH"
bash tools/stage-system.sh --arch "$TARGET_ARCH"
ok "原生库 SHA-256 校验通过并已放入 rootfs"

step "5/7 写入 .env 并构建启动容器（HTTP ${HTTP_PORT} / TCP ${DECRYPT_PORT}）"
cat > .env <<EOF
HTTP_PORT=${HTTP_PORT}
DECRYPT_PORT=${DECRYPT_PORT}
TARGET_ARCH=${TARGET_ARCH}
RUNTIME_PLATFORM=${RUNTIME_PLATFORM}
EOF
DOCKER_BUILDKIT=1 docker compose up -d --build

step "6/7 等待 wrapper 就绪"
for _ in $(seq 1 60); do
  if health="$(curl --noproxy "*" -fsS "${WRAPPER_URL}/health" 2>/dev/null || true)"; then
    if printf '%s' "$health" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get("version")=="0.0.2"; assert d.get("runtime",{}).get("playback_ready") is True' 2>/dev/null; then
      ok "wrapper-v2 0.0.2 已就绪，FairPlay 运行时可用"
      break
    fi
  fi
  sleep 2
done
if ! curl --noproxy "*" -fsS "${WRAPPER_URL}/health" >/dev/null 2>&1; then
  die "wrapper 未就绪，请执行：cd $WRAPPER_DIR && docker compose logs -f wrapper"
fi

step "7/7 登录 Apple ID（凭据仅发送至本机，不写入脚本或 .env）"
current_auth="$(curl --noproxy "*" -fsS "${WRAPPER_URL}/me" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("auth",{}).get("state",""))')"
if [[ "$current_auth" == "authenticated" || "$current_auth" == "logged_in" ]]; then
  ok "已有有效登录会话，无需重新登录"
else
  read -r -p "Apple ID: " apple_id
  read -rs -p "密码（建议 App 专用密码，输入不回显）: " apple_pass
  printf '\n'
  login_json="$(python3 -c 'import json,sys; print(json.dumps({"username":sys.argv[1],"password":sys.argv[2]}))' "$apple_id" "$apple_pass")"
  unset apple_pass
  code="$(printf '%s' "$login_json" | curl --noproxy "*" -sS -o /tmp/amdl-wrapper-login.json -w '%{http_code}' \
    -X POST "${WRAPPER_URL}/login" -H 'content-type: application/json' --data-binary @-)"
  if [[ "$code" == "202" ]]; then
    echo "需要两步验证。"
    read -r -p "6 位验证码: " tfa_code
    tfa_json="$(python3 -c 'import json,sys; print(json.dumps({"code":sys.argv[1]}))' "$tfa_code")"
    printf '%s' "$tfa_json" | curl --noproxy "*" -fsS -X POST "${WRAPPER_URL}/login/2fa" \
      -H 'content-type: application/json' --data-binary @- >/dev/null
  elif [[ "$code" != "200" ]]; then
    cat /tmp/amdl-wrapper-login.json; echo
    die "wrapper 登录失败（HTTP $code）"
  fi
  rm -f /tmp/amdl-wrapper-login.json
  ok "登录完成，会话已持久化在 $WRAPPER_DIR/data"
fi

step "把地址写入应用配置"
python3 - "$WRAPPER_URL" "$DECRYPT_PORT" <<'PY'
import json, os, sys, tempfile
url, port = sys.argv[1], int(sys.argv[2])
path = os.path.expanduser("~/Library/Application Support/AppleMusicDownloader/settings.json")
os.makedirs(os.path.dirname(path), exist_ok=True)
try:
    with open(path, encoding="utf-8") as f:
        doc = json.load(f)
    if not isinstance(doc, dict):
        doc = {}
except (OSError, ValueError):
    doc = {}
doc.update({
    "wrapper_enabled": True,
    "wrapper_url": url,
    "wrapper_decrypt_host": "127.0.0.1",
    "wrapper_decrypt_port": port,
    "codec_song": "atmos",
})
fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".settings-", suffix=".tmp")
with os.fdopen(fd, "w", encoding="utf-8") as f:
    json.dump(doc, f, ensure_ascii=False, indent=2)
os.replace(tmp, path)
print(path)
PY
ok "已写入应用设置并默认选择 Dolby Atmos"

echo
echo "全部配好。请重启 Apple Music Downloader（或在「设置 → Dolby Atmos 原版 · Wrapper v2」点「检测连接」）。"
echo "看到「✓ 已就绪」后，下载时即会尝试 Atmos 原版；若某首歌没有 Atmos 版本会自动回退 AAC (web)。"
echo "wrapper 日志：cd $WRAPPER_DIR && docker compose logs -f wrapper"
