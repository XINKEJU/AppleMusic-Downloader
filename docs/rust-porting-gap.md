# Rust 重写版移植缺口清单

> 对照基线：原版 Python 实现 `src/amdl/*.py`（约 4350 行）及其依赖的 gamdl 3.9 CLI（`cli_config.py` 共 47 个长选项）
> 对比对象：`rust/crates/*`（`amdl-core` / `amdl-server` / `amdl-cli` / `amdl-app` 等，约 2.5 万行）
> 盘点日期：2027-01-01 ｜ 状态：待评审
> 实现进度（2027-01-01）：P0 全部、P1 全部、P2 的 `syllable-lyrics` 逐字/翻译歌词、wrapper `/playback` 接入、`/docs` 与 `/redoc`、SPA 回退、CORS、端口顺延均已完成；P3 的 `post` 上传视频与 `artist` 艺人页（含 `--artist-auto-select`）已完成；PlayReady 评估结论为**暂缓（不做）**（`docs/playready-evaluation.md`），`/api/info` 已显式返回 `supported_drm_backends` 与 `unsupported_capabilities`（G-18）。全部 19 项任务（G-01~G-19）已完成，其中 G-19 补齐了单实例二次启动唤醒已有窗口（锁端口 `show` 消息 → 主窗口置前）；逐项证据见 `docs/rust-porting-tasks.md`。

## 0. 结论摘要

**核心下载链路已完成移植**（解析、取流、解密、转码、打标签、歌词基础转换、歌单/专辑/音乐视频、队列与 WebSocket 进度均已可用并经真网验证）。剩余缺口集中在四类：**边缘下载能力**、**CLI 参数面**、**服务端/桌面壳细节**、**结构体里声明但未接线的字段**。无阻断性缺陷，均可在现有架构内增量补齐。

| 优先级 | 缺口 | 影响 | 估算量级 |
|---|---|---|---|
| P0 | 歌单解析进度事件（`parsing`）从未发出 | 前端解析进度 UI 恒不显示 | 1 处调用 + 遍历回调，约 30 行 |
| P0 | `read_urls_as_txt` 未接线 | 该选项传入后无效果 | 约 10 行 |
| P1 | Rust CLI 参数面远小于原版（9 个下载参数 vs 47 个选项） | CLI 用户只能改 `settings.json` 间接使用 | clap 批量声明 + 映射 |
| P1 | 桌面单实例锁缺失 | 重复启动会各自拉起 native-lite helper | 引入 `tauri-plugin-single-instance` |
| P2 | 逐字/翻译 TTML 歌词（`syllable-lyrics`） | 拿不到音节级与翻译歌词 | 新增接口调用 + TTML 解析格式化 |
| P2 | wrapper `/playback` 未接入下载链路 | wrapper 模式下与 Python 行为不一致，未真网联调 | 接入已有 `get_playback` + 联调 |
| P2 | `/docs`、`/redoc`、CORS、SPA fallback、端口顺延 | 开发体验与部署兼容性下降 | 路由/中间件/启动逻辑 |
| P3 | PlayReady（`prd-path`）评估结论：暂缓（不做）；`post`/`artist` 已完成 | 无功能阻断；仅保留明确报错与能力标注 | 单页调研（已完成）+ G-18 能力标注（已完成） |

---

## 1. 核心下载链路缺口

### 1.1 歌单解析进度事件（P0）

| 项 | 内容 |
|---|---|
| 原版行为 | 解析歌单/专辑/艺人时逐项上报 `{completed, total, current_title}`，前端显示"正在获取歌单信息… / 已解析 N/M 首" |
| 原版证据 | `src/amdl/core_downloader.py` 解析回调；`src/amdl/task_manager.py:375-384` 广播 `type: "parsing"` |
| Rust 现状 | **死代码**。`rust/crates/amdl-core/src/task.rs:251` 已定义 `pub fn parsing()`（事件字段见 `task.rs:65`、`task.rs:259-261`），但 `engine.rs` 中 `parsing` 出现次数为 **0**，从未调用 |
| 连带影响 | 前端 `queue.tsx` 的解析进度 UI 永远不会出现（通道存在但无数据） |
| 建议 | 在 `collection.rs` 的列表遍历循环内接入回调并透传到 `TaskReporter::parsing` |

### 1.2 `read_urls_as_txt`（P0）

| 项 | 内容 |
|---|---|
| 原版行为 | 将传入参数按文本文件逐行展开为 URL 列表 |
| 原版证据 | `src/amdl/core_downloader.py:782`（字段）、`core_downloader.py:811`（展开逻辑） |
| Rust 现状 | `options.rs:95`、`options.rs:137` 定义了字段与默认值，`engine.rs` 中**零引用**，字段空转 |
| 建议 | 在 `engine.rs` 入口解析 URL 列表前插入按行读取分支（注意编码与空行/注释过滤） |

### 1.3 逐字 / 翻译 TTML 歌词（P2）

| 项 | 内容 |
|---|---|
| 原版行为 | 当 `synced_lyrics_format=ttml` 时请求 `GET /v1/catalog/{sf}/songs/{id}/syllable-lyrics?l=..&extend=ttmlLocalizations`，优先取 `attrs["ttmlLocalizations"]`，拿回音节级 + 多语言翻译 TTML 并做空白保真格式化 |
| 原版证据 | `core_downloader.py:885-897`、`core_downloader.py:1400-1405` |
| Rust 现状 | **未移植**。`lyrics.rs` 只读 `relationships/lyrics/attributes/ttml`；全仓 `grep syllable` 零命中；TTML 输出仅回显原始字符串 |
| 影响 | 仅影响 `ttml` 歌词格式的逐字/翻译场景，默认 LRC/SRT 路径不受影响 |
| 建议 | 新增接口方法；TTML 需补解析与格式化（不能只回显） |

### 1.4 上传视频（post / UGC）与 `quality_post`（P3）

| 项 | 内容 |
|---|---|
| 原版行为 | 通过 gamdl 的 `AppleMusicUploadedVideoInterface` 下载用户上传视频，`quality_post` 控制清晰度 |
| Rust 现状 | **已实现（2027-01-01）**：`collection.rs` 解析 `post` 并调用 `get_uploaded_video` 校验；`download.rs::download_uploaded_video` 按 `quality_post` 从 `assetTokens` 选择清晰度（`ask` 明确报不支持交互选择），复用封面/标签/命名模板/时长校验/MP4 标签链路；输出 `.m4v` |
| 验证 | 本地桩单测覆盖解析、下载、跳过已有、`quality_post` 选择与非法/空 `assetTokens` 报错；未做真网联调 |

### 1.5 艺人页 `/artist/`（P3）

| 项 | 内容 |
|---|---|
| 原版行为 | 拉取艺人页，默认取 `main-albums`（`items[:1]`），或由 `--artist-auto-select` 指定媒体类型并选择全部条目；按类型展开专辑/歌曲/音乐视频 |
| Rust 现状 | **已实现（2027-01-01）**：新增 `ArtistMediaType` 与 `--artist-auto-select`；`collection.rs` 解析 `views/relationships` 并跟随 `next` 分页（`get_extended_api_data`）；专辑通过 `get_album` 展开曲目；解析进度复用 G-01；`get_artist` 查询参数改为 gamdl 的 `limit[<类型>]` 形式 |
| 验证 | 本地桩单测覆盖分页（两页 3 首 + 5 次进度事件）、默认首张主专辑、auto-select 全量主专辑展开；未做真网联调 |

### 1.6 wrapper `/playback` 接口未接入（P2）

| 项 | 内容 |
|---|---|
| 原版行为 | wrapper 模式下先用 `wrapper_api.get_playback(media_id)` 取 stream info/标签，失败或无 wrapper 才回退 `get_webplayback` |
| 原版证据 | `core_downloader.py:962` |
| Rust 现状 | `wrapper.rs:153` 已实现 `get_playback`（含单测 `wrapper.rs:258`），但 `download.rs` 从未调用，全链路只走 `get_webplayback`；FairPlay wrapper 分支亦未真网联调 |
| 风险 | wrapper 模式下的行为与 Python 版不一致，且该分支缺少实网验证证据 |
| 建议 | 接入下载链路并补一次真网联调记录 |

---

## 2. CLI 参数面缺口（P1）

Rust 版 `amdl-cli/src/main.rs` 仅 5 个子命令：`serve`（`--host/--port`）、`download`（9 个参数：`urls` + `--output/--codec/--cookies/--wvd/--language/--audio-format/--video-format/--ffmpeg`）、`deps --install`、`version`、`paths`。

原版 `src/amdl/cli.py` 入口与透传能力对比：

| 类别 | 原版存在、Rust 缺失 |
|---|---|
| 入口与兼容 | `desktop` 子命令、`--server` / `--desktop` 兼容别名、`--gamdl-help`、`$PORT` 环境变量、`serve --log-level` |
| 歌词 | `--synced-lyrics-format`、`--synced-lyrics-only`、`--no-synced-lyrics` |
| 封面/歌单 | `--save-cover`、`--save-playlist`、`--cover-format`、`--cover-size` |
| 文件与命名 | `--overwrite`、`--temp-path`、`--read-urls-as-txt`、8 个模板参数、`--truncate`、`--exclude-tags` |
| 音视频规格 | `--song-codec-priority`、`--music-video-codec`、`--music-video-resolution`、`--uploaded-video-quality` |
| 运行控制 | `--download-mode`、`--log-level`、`--log-file` |
| DRM/账号 | `--use-wrapper`、`--wrapper-url` / `--wrapper-decrypt-host` / `--wrapper-decrypt-port`、`--drm-backend`（playready）、`--prd-path` |

> 说明：`download_mode` / `mp4box_path` / `nm3u8dlre_path` 属**有意取舍**（见 §4），但 CLI 层其余选项属纯能力缺失。`--drm-backend playready` / `--prd-path` 保持明确报错，评估结论见 `docs/playready-evaluation.md`（暂缓，不做）。clap 可直接声明并映射到既有 `DownloadOptions`，大部分无需改核心逻辑。

---

## 3. 服务端与桌面壳缺口

| # | 原版能力 | 原版位置 | Rust 现状 | 优先级 |
|---|---|---|---|---|
| 1 | OpenAPI 文档 `/docs`、`/redoc` | `server.py:98-99` | 无对应路由 | P2 |
| 2 | CORS 中间件（`AMDL_CORS_ORIGINS`） | `server.py:103-113` | 无 CORS 层，浏览器跨域开发失效（现以 loopback + Host/Origin 白名单收紧） | P2 |
| 3 | 非 `/api` 路径回退 `index.html` | `server.py:583` | `tower_http::ServeDir` 仅目录索引，未知路径 404 | P2 |
| 4 | 端口被占自动顺延（8000→8001…） | `server.py` 启动逻辑 | `serve` 绑定失败直接退出 | P2 |
| 5 | 桌面单实例锁（TCP 51999） | `server.py:640-662` | `amdl-app` 无 `tauri-plugin-single-instance`，重复启动会拉起多个 native-lite helper | P1 |

---

## 4. 声明但未生效的字段（需在代码或文档中明确取舍）

`download_mode`、`nm3u8dlre_path`、`mp4box_path`、`log_level`、`read_urls_as_txt`、`disable_music_video_skip`。

- **有意取舍（保留字段即可）**：自研 `hls.rs` 取代 yt-dlp / N_m3u8DL-RE；纯 Rust MP4 写标签取代 MP4Box；`tracing` 取代 `log_level`。
- **已修复**：`read_urls_as_txt`（G-02）；`quality_post` 已随 G-15 生效；`/api/info` 的 `supported_download_modes` 已置空（G-07）；`/api/info` 新增 `supported_drm_backends` 与 `unsupported_capabilities`（G-18），前端「设置 → 高级 → 能力说明」据此展示不生效项与暂不支持的 DRM 后端。
- **仍有取舍**：`download_mode`、`nm3u8dlre_path`、`mp4box_path` 仍作为兼容字段保留但不生效（已在 `unsupported_capabilities` 的 `external_downloaders` 条目中显式说明）。

---

## 5. 已对齐、无需补齐的模块

- `options.rs`：字段名、默认值、枚举校验与 `options.py` 一一对应。
- `converter.rs`：8 音频 + 7 视频预设、封面流 `-map 0:0 -map 0:1?`、取消轮询、参数白名单均对齐。
- `deps.rs`：比 Python 更完整（含 SHA-256 清单、ffprobe 一并解压）。
- `task.rs`：队列 / 并发 / 取消 / 日志上限 / WS 广播对齐。
- `server`：`/api/health`、`/api/info`、`/api/settings`、`/api/dependencies`、`/api/dependencies/download-progress`、`/api/system/check-update`、`/api/temp`、`/api/tasks*`、`/api/ws/{task_id}`、native/wrapper/library/local 等路由全覆盖。
- 核心能力：cookies / widevine / mux / tags / lyrics 基础 / TTML→LRC·SRT / 模板 / 封面 / 时长校验 / 歌单分页 / `.m3u8` / 音乐视频 / 上传视频（post）/ 艺人页 均已移植并具备本地桩验证。
- `enums.py`、`desktop_entry.py`、`utils.py`、`i18n.py` 属死代码或已被 Tauri/前端取代，不需移植。

---

## 6. 建议推进顺序

1. **P0**：补 `reporter.parsing` 事件（前端已有 UI，纯增量）；接 `read_urls_as_txt`。
2. **P1**：Rust CLI 参数对齐（clap 批量声明 + 映射 `DownloadOptions`）；桌面单实例插件。
3. **P2**：逐字/翻译 TTML 歌词；wrapper `/playback` 接入 + 真网联调；`/docs` 与 SPA fallback；端口顺延。
4. **P3（已完成）**：`post` 上传视频与 `artist` 页已移植；PlayReady 评估结论为暂缓（不做，见 `docs/playready-evaluation.md`）；`/api/info` 已通过 `supported_drm_backends` 与 `unsupported_capabilities` 显式标注（G-18），设置页「能力说明」同步展示。

---

## 附录：核查方法

- 逐模块对照 `src/amdl/*.py` 与 `rust/crates/amdl-*/src/*.rs`，对 60+ 关键字（`syllable`、`read_urls_as_txt`、`parsing`、`get_playback`、`save_cover`、`exclude_tags`、`mp4box` 等）做全仓检索。
- 以 `grep` 命中数区分"字段存在"与"字段被消费"：仅出现在 `options.rs` 结构体/默认值中的字段判为未接线。
- 前端 `src/frontend/app` 中对解析进度、下载模式等 UI 的引用用于确认缺口在后端的对应关系。
- 证据行号以 2027-01-01 工作区源码为准，后续改动可能漂移，合并前请复核。
