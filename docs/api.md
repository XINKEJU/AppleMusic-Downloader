# AMDL API Guide

> 对齐版本：`2.5.2`（`src/amdl/__init__.py`）  
> Base URL: `http://127.0.0.1:8000`

---

## 鉴权与访问控制

AMDL 默认仅允许本机回环地址（`127.0.0.1` / `::1` / `localhost`）访问 `/api/*`。

- 需要局域网/公网访问时，设置环境变量 `AMDL_API_TOKEN`，并在请求中携带以下任一形式：
  - `Authorization: Bearer <token>`
  - `X-AMDL-Token: <token>`
  - `?token=<token>`（供 WebSocket 使用）
- 设置 token 后，非回环客户端必须提供正确 token，否则返回 `403`；未设置 token 时非回环客户端一律 `403`。
- `/api/health` 免鉴权，供容器健康检查使用；WebSocket `/api/ws/{task_id}` 使用同一鉴权规则。
- `/api/dependencies` 的自定义可执行文件路径仅接受白名单文件名（ffmpeg、ffprobe、MP4Box、N_m3u8DL-RE）。

---

## System

### GET /api/health

健康检查（免鉴权）。

```json
{"status": "ok", "version": "2.5.2"}
```

### GET /api/info

获取支持的枚举与转换格式（动态渲染用）。

```json
{
  "api_version": "2.5.2",
  "supported_codecs_song": [{"value": "aac-web", "label": "AAC_WEB"}],
  "supported_codecs_music_video": [{"value": "h264", "label": "H264"}],
  "supported_cover_formats": [{"value": "jpg", "label": "JPG"}],
  "supported_download_modes": [{"value": "ytdlp", "label": "YTDLP"}],
  "supported_audio_conversion_formats": ["mp3", "flac", "wav", "aac", "m4a", "ogg", "wma", "alac"],
  "supported_video_conversion_formats": ["mp4", "mov", "mkv", "avi", "wmv", "flv", "webm"]
}
```

### GET /api/settings / POST /api/settings

读取/合并保存用户偏好设置（JSON 对象，按 key 增量合并）。

### GET /api/dependencies

检查外部依赖是否就绪。

| 参数 | 说明 |
|---|---|
| `ffmpeg_path` | 自定义 ffmpeg 路径（仅白名单文件名） |
| `ffprobe_path` | 自定义 ffprobe 路径 |
| `mp4box_path` | 自定义 MP4Box 路径 |
| `nm3u8dlre_path` | 自定义 N_m3u8DL-RE 路径 |

```json
{
  "all_ok": true,
  "dependencies": [
    {"name": "ffmpeg", "found": true, "path": "/opt/homebrew/bin/ffmpeg", "version": "ffmpeg version ..."},
    {"name": "ffprobe", "found": true, "path": "/opt/homebrew/bin/ffprobe", "version": "ffprobe version ..."},
    {"name": "MP4Box", "found": false, "path": null, "version": null},
    {"name": "N_m3u8DL-RE", "found": true, "path": "...", "version": "..."}
  ]
}
```

### GET /api/dependencies/download-progress

获取启动时自动下载依赖的进度。

### GET /api/system/check-update?force=false

检查 GitHub Releases 最新版本（结果缓存 10 分钟）。

### DELETE /api/temp

清理临时目录。

---

## Tasks

### POST /api/tasks

提交下载任务。请求体为 `DownloadOptions`（唯一定义见 `src/amdl/options.py`），常用字段：

```json
{
  "urls": ["https://music.apple.com/us/album/xxx"],
  "cookies_path": "/path/to/cookies.txt",
  "output_path": "./Apple Music",
  "temp_path": "./temp",
  "ffmpeg_path": "ffmpeg",
  "nm3u8dlre_path": "N_m3u8DL-RE",
  "max_concurrent_downloads": 2,
  "download_mode": "ytdlp",
  "codec_song": "aac-web",
  "codec_music_video": "h264",
  "quality_uploaded_video": "best",
  "synced_lyrics_format": "lrc",
  "cover_format": "jpg",
  "cover_size": 1200,
  "audio_format": null,
  "video_format": null,
  "overwrite": false,
  "save_cover": false,
  "save_playlist": false,
  "synced_lyrics_only": false,
  "no_synced_lyrics": false,
  "read_urls_as_txt": false,
  "language": "en-US",
  "log_level": "INFO"
}
```

**必填**：`urls`、`cookies_path`。完整字段及校验器见 `src/amdl/options.py`。  
**枚举**：`download_mode`: `ytdlp` / `nm3u8dlre`；`cover_format`: `jpg` / `png` / `raw`；其余枚举见 `/api/info`。

响应：`{"task_id": "...", "status": "pending", "message": "Task submitted"}`

> `disable_music_video_skip` 为兼容保留字段，gamdl 3.x 无对应实现，提交后会被忽略。

### GET /api/tasks?include_logs=false

获取任务列表（按创建时间倒序）。默认**不返回日志**以控制轮询体积；设为 `true` 时包含每个任务最近 2000 条日志。已结束任务最多保留 50 条。

播放列表解析期间 `parsing` 包含 `completed`、`total`、`current_title`；`total` 在曲目列表可用前为 `null`。`progress` 同时报告下载进度。

### GET /api/tasks/{task_id}

获取单个任务详情（含日志）。任务不存在返回 404。

### DELETE /api/tasks/{task_id}?delete=false

取消等待中/运行中的任务（同时终止关联的下载子进程）；`delete=true` 或对已结束任务调用时直接移除记录。

### DELETE /api/tasks

清空所有已结束任务。

---

## WebSocket

### WS /api/ws/{task_id}

实时进度推送（需满足鉴权规则）。消息类型：

| `type` | 说明 |
|---|---|
| `subscribed` | 订阅成功，附带当前快照 |
| `parsing` | 播放列表解析进度（`{completed, total, current_title}`，结束时为 `null`） |
| `item_progress` | 当前曲目下载进度（`{title, percent, downloaded_bytes, total_bytes}`） |
| `progress` | 整体曲目进度（`{completed, total, percent}`） |
| `status` | 任务状态变更（含日志与错误数） |
| `error` | 任务不存在 |

客户端可发送 `{"type": "ping"}`，服务端回复 `{"type": "pong"}`。

---

## Static Files (Desktop Mode)

桌面模式（`--desktop`）下 API 同时提供 Next.js 前端构建产物：

| Route | Serves |
|---|---|
| `GET /` | `src/frontend/out/index.html` |
| `GET /*` | `src/frontend/out/*`（SPA fallback） |

---

## Quick Start

```bash
# 启动 API（远程访问务必设置 AMDL_API_TOKEN）
AMDL_API_TOKEN=my-secret python -m amdl server --host 0.0.0.0 --port 8000

# 本机桌面应用
python -m amdl desktop

# 健康检查
curl http://127.0.0.1:8000/api/health

# 带鉴权调用示例
curl -H "X-AMDL-Token: my-secret" http://127.0.0.1:8000/api/dependencies

# 提交下载任务
curl -X POST http://127.0.0.1:8000/api/tasks \
  -H "Content-Type: application/json" \
  -H "X-AMDL-Token: my-secret" \
  -d '{"urls":["https://music.apple.com/us/album/xxx"],"cookies_path":"/path/to/cookies.txt"}'
```
