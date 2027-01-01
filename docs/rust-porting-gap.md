# Rust 重写版移植缺口清单

> 对照基线：原版 Python 实现 `src/amdl/*.py`（约 4350 行）及其依赖的 gamdl 3.9 CLI（`cli_config.py` 共 47 个长选项）
> 对比对象：`rust/crates/*`（`amdl-core` / `amdl-server` / `amdl-cli` / `amdl-app` 等，约 2.5 万行）
> 盘点日期：2027-01-01 ｜ 状态：待评审
> 实现进度（2027-01-01）：P0 全部、P1 全部、P2 的 `syllable-lyrics` 逐字/翻译歌词、wrapper `/playback` 接入、`/docs` 与 `/redoc`、SPA 回退、CORS、端口顺延均已完成；P3 的 `post` 上传视频与 `artist` 艺人页（含 `--artist-auto-select`）已完成；PlayReady 评估结论为**暂缓（不做）**（`docs/playready-evaluation.md`），`/api/info` 已显式返回 `supported_drm_backends` 与 `unsupported_capabilities`（G-18）。全部 19 项任务（G-01~G-19）已完成，其中 G-19 补齐了单实例二次启动唤醒已有窗口（锁端口 `show` 消息 → 主窗口置前）；逐项证据见 `docs/rust-porting-tasks.md`。

## 0. 结论摘要

**核心下载链路与 G-01~G-19 全部移植任务已完成**（解析进度、txt 展开、CLI 全参数、单实例锁与唤醒、逐字/翻译歌词、wrapper `/playback` 接入、`/docs` `/redoc`、SPA 回退、CORS、端口顺延、`post` 上传视频、`artist` 页、能力标注）。剩余事项不再是移植缺口，而是**有意取舍**、**真网联调待闭环**与**桌面壳/发布尾项**：

| 类别 | 剩余项 | 状态 |
|---|---|---|
| 有意不做 | PlayReady（`prd-path`） | 评估结论「暂缓（不做）」（`docs/playready-evaluation.md`），CLI 明确报错并由 `/api/info` 标注 |
| 兼容占位 | `download_mode`、`nm3u8dlre_path`、`mp4box_path`、`disable_music_video_skip` | 原版已弃用或由自研链路替代，见 §4 与 `unsupported_capabilities` |
| 真网待闭环 | wrapper `/playback`（账号设备数上限）、`syllable-lyrics` / `post` / `artist` 的真网验证、自有 `.wvd` | 均有本地桩单测；12 项 `#[ignore]` 真网用例见 `docs/rust-porting-tasks.md` 已知边界 |
| 桌面壳/发布尾项 | 系统托盘、自动更新 UI、原生文件选择的前端接线、M6 交叉编译/签名公证/v3.0、GPL 许可决策 | `docs/rust-rewrite-plan.md` §5、§7 |

---

## 1. 核心下载链路缺口

### 1.1 歌单解析进度事件（P0）

| 项 | 内容 |
|---|---|
| 原版行为 | 解析歌单/专辑/艺人时逐项上报 `{completed, total, current_title}`，前端显示"正在获取歌单信息… / 已解析 N/M 首" |
| 原版证据 | `src/amdl/core_downloader.py` 解析回调；`src/amdl/task_manager.py:375-384` 广播 `type: "parsing"` |
| Rust 现状 | **已实现（G-01）**：`collection.rs` 增加 `ParseProgress` 回调并在列表遍历/分页处逐项上报 `{completed,total,current_title}`，`engine.rs` 透传到 `TaskReporter::parsing`，解析结束或报错路径发送 `None` 清空 |
| 验证 | 歌单、艺人页等单测覆盖进度事件序列与终态清理；前端 `queue.tsx` 解析进度通道已接通 |

### 1.2 `read_urls_as_txt`（P0）

| 项 | 内容 |
|---|---|
| 原版行为 | 将传入参数按文本文件逐行展开为 URL 列表 |
| 原版证据 | `src/amdl/core_downloader.py:782`（字段）、`core_downloader.py:811`（展开逻辑） |
| Rust 现状 | **已实现（G-02）**：`engine.rs::expand_urls` 按 txt 文件逐行展开 URL，忽略空行并过滤首尾空白，缺失/不可读时报错明确指出文件路径；CLI `--read-urls-as-txt` 已映射到该字段 |
| 验证 | 单测覆盖正常展开、混合空行、文件不存在、无有效 URL 报错 |

### 1.3 逐字 / 翻译 TTML 歌词（P2）

| 项 | 内容 |
|---|---|
| 原版行为 | 当 `synced_lyrics_format=ttml` 时请求 `GET /v1/catalog/{sf}/songs/{id}/syllable-lyrics?l=..&extend=ttmlLocalizations`，优先取 `attrs["ttmlLocalizations"]`，拿回音节级 + 多语言翻译 TTML 并做空白保真格式化 |
| 原版证据 | `core_downloader.py:885-897`、`core_downloader.py:1400-1405` |
| Rust 现状 | **已实现（G-08、G-09）**：`apple_music.rs::get_syllable_lyrics` 请求 `syllable-lyrics?l=..&extend=ttmlLocalizations`，`lyrics.rs` 实现 `ttml_from_syllable_response` 与逐字/翻译 TTML 格式化，并与 Python `_format_ttml` 逐字节对比；失败自动回退 `relationships/lyrics/attributes/ttml` |
| 验证 | 本地桩单测覆盖成功、缺 `ttmlLocalizations` 回退、404 回退、翻译行空白保真与 LRC/SRT 回归；尚未做真网联调 |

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
| Rust 现状 | **已接入（G-10）**：`download.rs::fetch_playback_sources` 优先调用 `wrapper_playback_for`（`/playback?adam_id=`），失败或无 wrapper 时回退 `get_webplayback`；标签与流来源按 `PlaybackSources` 回退链消费 |
| 验证 | 本地桩覆盖成功、失败回退、未配置 wrapper、资料库曲目、web 编码五条路径；本机已部署 wrapper-v2 `0.0.2` 并验证 `/me` 协议兼容，但 `/playback` 真网受 Apple ID 设备数上限阻塞（详见 `docs/rust-porting-tasks.md` G-10 边界） |

---

## 2. CLI 参数面缺口（P1）

Rust CLI 参数面已按 G-03~G-05 与原版对齐：`desktop` 子命令、`--server` / `--desktop` 别名、`--gamdl-help`、`$PORT`、端口顺延，以及歌词/封面/命名/规格/DRM/wrapper 全量下载参数均已声明并映射到 `DownloadOptions`。`--log-level` 与 `--log-file` 实际驱动 `tracing` 过滤与文件输出。

下表保留原版参数分类作为对照，除 `download_mode`（兼容占位）与 `--drm-backend playready` / `--prd-path`（明确未支持）外，**均已实现**：

| 类别 | 原版参数（Rust 现状） |
|---|---|
| 入口与兼容 | `desktop` 子命令、`--server` / `--desktop` 兼容别名、`--gamdl-help`、`$PORT` 环境变量、`serve --log-level` |
| 歌词 | `--synced-lyrics-format`、`--synced-lyrics-only`、`--no-synced-lyrics` |
| 封面/歌单 | `--save-cover`、`--save-playlist`、`--cover-format`、`--cover-size` |
| 文件与命名 | `--overwrite`、`--temp-path`、`--read-urls-as-txt`、8 个模板参数、`--truncate`、`--exclude-tags` |
| 音视频规格 | `--song-codec-priority`、`--music-video-codec`、`--music-video-resolution`、`--uploaded-video-quality` |
| 运行控制 | `--download-mode`、`--log-level`、`--log-file` |
| DRM/账号 | `--use-wrapper`、`--wrapper-url` / `--wrapper-decrypt-host` / `--wrapper-decrypt-port` 已接入；`--drm-backend playready` / `--prd-path` 接受并明确报未支持 |

> 说明：`download_mode` / `mp4box_path` / `nm3u8dlre_path` 属**有意取舍**（见 §4）。`--drm-backend playready` / `--prd-path` 保持明确报错，评估结论见 `docs/playready-evaluation.md`（暂缓，不做）。

---

## 3. 服务端与桌面壳缺口

| # | 原版能力 | 原版位置 | Rust 现状 | 任务 |
|---|---|---|---|---|
| 1 | OpenAPI 文档 `/docs`、`/redoc` | `server.py:98-99` | 已实现（静态 `openapi.json` + Swagger UI / ReDoc CDN；离线可用 `/openapi.json`） | G-11 |
| 2 | CORS 中间件（`AMDL_CORS_ORIGINS`） | `server.py:103-113` | 已实现（默认关闭，仅环境变量非空时启用白名单） | G-14 |
| 3 | 非 `/api` 路径回退 `index.html` | `server.py:583` | 已实现（`ServeDir::fallback(ServeFile)`；`/api/*` 仍返回 JSON 404） | G-12 |
| 4 | 端口被占自动顺延（8000→8001…） | `server.py` 启动逻辑 | 已实现（8000 起顺延最多 50 个端口） | G-13 |
| 5 | 桌面单实例锁（TCP 51999） | `server.py:640-662` | 已实现（纯 std 绑定 + `show` 唤醒消息，二次启动置前已有窗口） | G-06、G-19 |

---

## 4. 声明但未生效的字段（需在代码或文档中明确取舍）

`download_mode`、`nm3u8dlre_path`、`mp4box_path`、`log_level`、`read_urls_as_txt`、`disable_music_video_skip`、`quality_post`。

- **已消费**：`read_urls_as_txt`（G-02，`engine.rs::expand_urls`）；`quality_post`（G-15，`download.rs::uploaded_video_stream_url`）；`log_level` / `log_file`（G-03，`amdl-cli` 驱动 `tracing`）；`disable_music_video_skip` 在原版 `options.py:70` 已标注 Deprecated（gamdl 3.x 无等价开关），Rust 与 Python 同口径保留兼容占位。
- **有意取舍（保留字段但不生效）**：自研 `hls.rs` 取代 yt-dlp / N_m3u8DL-RE；纯 Rust MP4 写标签取代 MP4Box；`tracing` 取代 `log_level` 的底层实现。`download_mode`、`nm3u8dlre_path`、`mp4box_path` 已在 `unsupported_capabilities.external_downloaders` 中显式说明，`supported_download_modes` 已置空（G-07）；`supported_drm_backends` 与 `unsupported_capabilities`（G-18）在前端「设置 → 高级 → 能力说明」展示。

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

P0~P3 的 19 项移植任务（G-01~G-19）均已完成，逐项证据见 `docs/rust-porting-tasks.md`。后续按以下顺序推进非移植事项：

1. **真网闭环**：释放 Apple ID 设备槽位后复跑 wrapper `/playback` 真网用例；补 `syllable-lyrics` / `post` / `artist` 与自有 `.wvd` 的真网验证。
2. **桌面壳尾项**：系统托盘、自动更新 UI、前端接入原生文件选择命令（见 `docs/rust-rewrite-plan.md` §5、§7）。
3. **发布工程（M6）**：GPL-3.0 许可决策、macOS 有效签名与公证、交叉编译、体积与启动基准、v3.0 发布。
4. **PlayReady**：按 `docs/playready-evaluation.md` §4 的触发条件重开评估；当前维持暂缓（不做）。

---

## 附录：核查方法

- 逐模块对照 `src/amdl/*.py` 与 `rust/crates/amdl-*/src/*.rs`，对 60+ 关键字（`syllable`、`read_urls_as_txt`、`parsing`、`get_playback`、`save_cover`、`exclude_tags`、`mp4box` 等）做全仓检索。
- 以 `grep` 命中数区分"字段存在"与"字段被消费"：仅出现在 `options.rs` 结构体/默认值中的字段判为未接线。
- 前端 `src/frontend/app` 中对解析进度、下载模式等 UI 的引用用于确认缺口在后端的对应关系。
- 证据行号以 2027-01-01 工作区源码为准，后续改动可能漂移，合并前请复核。
