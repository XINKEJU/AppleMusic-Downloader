# Rust 完全重构计划（AMDL）

状态：进行中 · 起始 2026-12-29 · 目标：用 Rust 重写后端与下载内核，前端复用现有 React/Next 静态产物，最终以 Tauri 2 打包为单文件小体积桌面应用。

## 1. 为什么重构

- 分发体积：Python + PyInstaller + pywebview 的 DMG 约 29 MB（已瘦身），Rust 预期 8–15 MB。
- 启动与内存：Python 版冷启 1–2 s、常驻 100 MB 级；Rust 目标 0.2 s、30 MB 级。
- 依赖治理：去掉 Python 运行时与 `gamdl`/`yt-dlp` 的动态打包不确定性。

注意：下载速度本身由网络与 CDN 决定，转码由 FFmpeg 决定，解密已由 gamdl 自带的 Rust 扩展承担——重构的收益在体积、启动与分发，不在传输性能。

## 2. 目标架构

```
rust/
  Cargo.toml                     workspace
  crates/
    amdl-core/                   选项、配置、路径、枚举、转码参数、任务队列、下载引擎、HLS 下载
    amdl-mux/                    解密与 MP4 封装（已迁入，去 pyo3），源自 gamdl/downloader/ammuxer
    amdl-server/                 axum HTTP + WebSocket，路由与载荷对齐原 FastAPI
    amdl-cli/                    clap 入口（serve / download / version / paths）
    amdl-app/                    Tauri 2 桌面壳（已建）：随机回环端口内嵌 amdl-server，webview 同源加载前端产物
```

前端 `src/frontend`（Next.js 静态导出，约 2.7k 行 TSX）保持不变，由 `amdl-server` 托管静态资源，Tauri 壳仅负责窗口与系统集成。

## 3. 模块映射与进度

| Python 模块 | 行数 | Rust 对应 | 状态 |
|---|---:|---|---|
| `amdl/enums.py` + gamdl enums | ~100 | `amdl-core/src/enums.rs` | ✅ 已完成（含大小写/下划线兼容） |
| `amdl/converter.py` | 338 | `amdl-core/src/converter.rs` | ✅ 预设/参数、FFmpeg 子进程与取消轮询、可执行白名单；已接入 `NativeExecutor` |
| `amdl/options.py` | 191 | `amdl-core/src/options.rs` | ✅ 字段、默认值、别名、校验全部对齐 |
| `amdl/dependency_manager.py`（路径部分） | — | `amdl-core/src/paths.rs` | ✅ 已完成（`AMDL_DATA_DIR` / 源码树 / 用户目录） |
| `server.py` 设置读写 | — | `amdl-core/src/settings.rs` | ✅ 已完成（合并写、原子替换） |
| `task_manager.py` | 517 | `amdl-core/src/task.rs` | ✅ 队列/并发/取消/日志上限/WS 广播已完成；`NativeExecutor` 已接入 |
| `server.py` | 787 | `amdl-server/src/lib.rs` | ✅ 路由、鉴权/同源校验、依赖探测进度、更新检查均已移植；支持从已绑定 listener 启动 |
| `cli.py` | 185 | `amdl-cli/src/main.rs` | ✅ `serve`/`download`/`version`/`paths`/`deps` 已可用（`download` 合并 settings.json，走原生引擎与转码） |
| `cookies.txt` 解析 | — | `amdl-core/src/cookies.rs` | ✅ 已完成（Netscape 格式、`#HttpOnly_` 前缀、浮点过期时间） |
| `core_downloader.py` | 1506 | `amdl-core/src/download.rs` + `engine.rs` + `collection.rs` + `duration.rs` + `playlist.rs` | ✅ 单曲/专辑/歌单/音乐视频链路、标签/歌词/封面、重试、时长校验、`.m3u8` 歌单、`item_progress` 实时进度；转码已接入 |
| `dependency_manager.py`（下载/解压） | 663 | `amdl-core/src/deps.rs` + `paths::which` | ✅ 平台 URL/镜像回退、流式下载、SHA-256 清单、zip/tar.gz/tar.xz/raw 安全解压、winget、进度状态；`amdl deps` 与 `/api/dependencies` 已接入 |
| `desktop_entry.py` + pywebview | 141 | `amdl-app`（Tauri 2） | ✅ 随机回环端口内嵌 axum、webview 同源加载、导航白名单、原生文件选择命令、macOS bundle/DMG 已产出 |
| gamdl `api/apple_music.py` | 789 | `amdl-core/src/apple_music.rs` | ✅ 已完成（真实账号联调通过） |
| gamdl `api/wrapper.py` | 178 | `amdl-core/src/wrapper.rs` | ✅ 已完成（含 2FA 登录，mock 测试覆盖） |
| gamdl `interface/*` | ~1800 | `amdl-core/src/interface.rs` + `m3u8.rs` + `cookies.rs` + `itunes.rs` + `widevine_cdm.rs` + `lyrics.rs` + `cover.rs` + `tagging.rs` + `template.rs` | ✅ 取流（web/non-web/library/音乐视频视频+音频轨选择）、TTML 歌词转 LRC/SRT/TTML、封面、标签映射、路径模板；Widevine CDM 已接入 `widevine 0.2.0`（真 `.wvd` 待实测） |
| gamdl `downloader/*`（含 ammuxer） | ~1800 + 3639 Rust | `amdl-core/src/hls.rs` + `download.rs` + `amdl-mux`（含 `tags.rs`） | ✅ HLS 下载器（含字节进度与总大小估算）、ammuxer 迁入、纯 Rust MP4 `ilst` 标签写入（含 `stco/co64` 偏移修补）；真实 CDN 实测 28 段/18.3 MB，标签/歌词/封面/专辑歌单/音乐视频取流真网验证通过 |

## 4. 阶段计划

- **M0 骨架（已完成）**：workspace、选项/配置/任务队列/HTTP+WS 服务、20 项单元测试通过、`cargo run -p amdl-cli -- version` 可运行。
- **M1 认证与元数据（已完成）**：developer token 抓取、Netscape cookie 解析、AMP API 客户端（目录/资料库/搜索/资产/扩展分页）、Wrapper v2 客户端（`/me`、`/playback`、2FA）、iTunes API。真实账号联调：cookies → account info（storefront 自动取 `cn`）→ 搜索 → `get_song` → `webplayback` 全部通过。
- **M2 取流与解密（基本完成）**：已完成 m3u8 解析（`#EXT-X-STREAM-INF` 变体、`#EXT-X-KEY` DRM）、web/non-web/library 三条取流路径、码流选择（enhanced 正则、non-enhanced codecs）、PSSH 提取与短 PSSH 重建、license 交换封装与 `WidevineCdm`/`WidevineSession` 会话式 trait。**Widevine CDM 已实现**（`widevine_cdm.rs`，`WvdCdm::from_wvd_file` / `from_wvd_bytes`，`LicenseType::STREAMING`，只取 `KeyType::CONTENT`），短 PSSH 重建与完整 PSSH box 两种输入均已验证可被 crate 的 `Pssh::from_bytes` 解析。实测：`aac-web` 拿到 `28:ctrp256` + 短 PSSH；`alac` 拿到完整 PSSH + FairPlay key。**待办**：用真实 `.wvd` 跑一次 license 交换（`AMDL_TEST_WVD` + `AMDL_TEST_COOKIES` 的 ignored 测试已就绪）；PlayReady 评估。
- **M3 下载与封装（单曲链路完成）**：
  - `amdl-mux`：迁入 gamdl 的 `mp4.rs`/`media.rs`/`decrypt.rs`，剥离全部 pyo3（`PyResult`→`MuxResult`、`PyErr`→`MuxError`、去掉 `py.detach` 与 Python 对象解包），保留 `decrypt_and_mux_hex`、`decrypt_and_mux_wrapper`、`WrapperDecryptSession`、`mux_decrypted_mp4_tracks`；原有 10 项测试全部通过。
  - `amdl-core/src/hls.rs`：媒体播放列表解析（`#EXT-X-MAP`、`#EXT-X-KEY` 含 IV、`#EXT-X-BYTERANGE`、`#EXT-X-MEDIA-SEQUENCE`、主列表回落）、并发分段下载（`buffered(8)`，保持顺序）、AES-128-CBC 分段解密、非 m3u8 直链回落。
  - `amdl-core/src/download.rs`：`download_song` 全链路（元数据 → 码流选择 → 下载前解密条件预检 → HLS → Widevine/FairPlay 解密 → 封装），默认路径模板 `{album_artist}/{album}/{track:02d} {title}.m4a`（多碟 `{disc}-{track:02d}`，无专辑回落 `Unknown Album`）。
  - `amdl-core/src/engine.rs`：`NativeExecutor` 实现 `DownloadExecutor`，识别单曲 URL/裸 id（含 `?i=` 优先），接入 `amdl serve` 与 `amdl download`。
  - 实测：真实 CDN 下载 `aac-web` 流 28 段 / 18.3 MB，产物含 `ftyp`+`moov`+`moof`；CLI 用真实 cookies 跑通认证与取流，并在缺少 `.wvd` 时于下载前快速失败。
  - **M3 尾巴（已完成）**：
    - `amdl-mux/src/tags.rs`：纯 Rust MP4 `udta/meta/ilst` 写入与回读（`TagAtom`/`build_ilst`/`apply_tags`/`read_tags`），`moov` 增长时按增量修补 `stco`/`co64`，临时文件 + `rename` 原子落盘；5 项单测。
    - `amdl-core/src/lyrics.rs`：TTML → LRC（10 ms 半入舍入）/SRT/TTML，处理 `quick-xml 0.43` 的 `GeneralRef` 实体事件与嵌套 `span`；7 项单测。
    - `amdl-core/src/tagging.rs` + `template.rs` + `cover.rs`：28 个字段的 `MediaTags`、iTunes atom 映射与 `exclude_tags`、`{field:02d}` 模板/字符清洗/截断/回退名、封面 URL 重写与 404 容忍。
    - `amdl-core/src/collection.rs`：URL 分类（歌曲/专辑/歌单/音乐视频/资料库，含 `?i=` 与 `pl.`/`p.`/`l.`/`i.` 形式）、专辑与歌单遍历、歌单 `next` 分页（游标去重、`trackCount` 完整性校验）。
    - `amdl-core/src/playlist.rs`：`.m3u8` 歌单写入（`#EXTM3U` 头、按 `playlist_track` 空位、相对路径正斜杠、乱序合并）。
    - `amdl-core/src/duration.rs`：已存在文件用 `ffprobe` 校验时长（±2 s 容差；不可校验视为失败、不完整则删除重下）。
    - 音乐视频：`m3u8.rs` 支持 `#EXT-X-MEDIA` 与 `RESOLUTION`；`interface.rs` 按 `avc1`/`hvc1` 与分辨率选视频轨、按 `audio-stereo-256/128/…` 选音频轨并分别提取 PSSH/FairPlay key；`download.rs::download_music_video` 下载双轨、解密、`decrypt_and_mux_*` 封装并写标签。
    - `engine.rs`：按 URL 类型分派、`buffer_unordered` 并发受 `max_concurrent_downloads` 限制、每曲 3 次重试（1.5 s，仅网络/5xx/429 重试，配置类错误快速失败）、`item_progress` 广播 `title/percent/downloaded_bytes/total_bytes`、完成事件与 `.m3u8` 收尾写入。
    - 真网验证（`AMDL_TEST_COOKIES`）：`live_song_metadata_tags_and_lyrics`（标签/42 行 LRC/38 KB 封面）、`live_album_and_playlist_traversal`（叶惠美 11 曲；歌单 33 曲分页校验）、`live_music_video_stream_info`（`avc1.640028` 1080p + `audio-stereo-256`，PSSH 与 FairPlay key 均存在）、`live_song_requires_cdm_fails_before_download`（无 `.wvd` 在下载前快速失败）。`live_song_download_end_to_end_with_tags` 需 `AMDL_TEST_WVD`，本机无设备文件未执行。
- **M4 转码与依赖管理（已完成）**：
  - `amdl-core/src/converter.rs`：8 种音频预设 / 7 种视频预设与封面流映射，`run_ffmpeg` 用 `kill_on_drop` + 50 ms 取消轮询替代全局子进程注册表（双管道并发排空，取消时最多等待 500 ms 收尾），`convert_file_list` 返回 `replacements`（原路径→新路径）供 `.m3u8` 重写；失败保留原文件。
  - `amdl-core/src/deps.rs`：平台 URL 与 R2 镜像回退（Windows `N_m3u8DL-RE` 先 raw `.exe` 再 GitHub `.zip`）、流式下载与可选 SHA-256 清单（`AMDL_DEP_SHA256_FILE`）、zip/tar.gz/tar.xz/raw 解压（拒绝绝对路径、盘符与 `..`）、Windows winget、macOS Homebrew 提示、`AMDL_BUNDLE_DIR` sidecar 复制、进度状态与 `ensure_dependencies_async` 后台启动。
  - 下载引擎接线：`engine.rs` 在每批下载后按 `audio_format`/`video_format` 调用 `convert_file_list`（`synced_lyrics_only` 跳过），更新 `.m3u8` 路径，尊重取消并把转换失败计入错误数；`duration.rs` 的 `resolve_ffprobe` 接入 PATH/bundle，并加 30 s 超时与 `kill_on_drop`。
  - 安全对齐：`deps::is_allowed_executable` / `resolve_safe_ffmpeg` / `is_allowed_ffprobe` 限制可执行的二进制文件名（canonical 目标名白名单），避免通过 `settings.json` 或任务提交的 `ffmpeg_path` 执行任意程序。
  - CLI：`amdl deps [--install]` 检查/安装依赖；`amdl download` 合并 `settings.json` 并新增 `--audio-format` / `--video-format` / `--ffmpeg` 参数。
  - 验证：workspace 137 项单元测试通过（core 117 + mux 15 + server 5）；`amdl deps` 真机识别 ffmpeg 9.1 与 N_m3u8DL-RE 0.6.0、MP4Box 缺失并给出提示；真 cookies CLI 跑通认证、设置合并与无 CDM 快速失败。
- **M5 桌面壳与前端（主体已完成）**：
  - `amdl-app`（Tauri 2.13.1）：启动即在 `127.0.0.1:0` 绑定随机回环端口，通过 `serve_listener` 在后台运行 `amdl-server`，主窗口用 `WebviewUrl::External` 同源加载 `http://127.0.0.1:<port>/`；前端所有 `/api/*` 与 `/ws/*` 相对请求无需改动、无 CORS/token 注入。
  - 导航白名单 `on_navigation` 仅放行该端口的本地 URL（拒绝 `127.0.0.1:<port>.evil.example` 等伪装及外部站点）；`Info.plist` 设置 `NSAllowsLocalNetworking=true` 以通过 macOS ATS。
  - `bundle.resources` 将 `src/frontend/out`（1.0 MB）打包到 `Contents/Resources/frontend`；`resolve_frontend_dir` 按环境变量 → sidecar → macOS `Contents/Resources` → 源码树顺序解析。
  - 原生文件选择命令（`pick_cookies_file` / `pick_wvd_file` / `pick_output_dir`）已通过 `tauri-plugin-dialog` 暴露，供后续前端接入；补齐前端设置页依赖的 `/api/system/check-update`（600 s 缓存、6 s 超时、版本比较、失败回退）。
  - 验证：workspace 141 项单元测试通过（core 117 + mux 15 + server 6 + app 3）；`tauri build` 产出 `.app` 9.05 MiB / `.dmg` 4.32 MiB；打包后二进制实跑，启动至监听 101 ms，`/api/health`、`/`（前端 index.html）、`/api/system/check-update` 均返回 200。
  - **M5 修复（GUI 相对路径 EROFS）**：Finder 启动 `.app` 时继承 `/` 为 CWD，macOS 根卷只读，导致 `settings.json` 中默认 `output_path: "./Apple Music"` 解析为 `/Apple Music` 并报 `os error 30`。现三层修复：`amdl-app::run` 启动时将 CWD 切到可写 `data_dir()`；`paths::resolve_writable_dir` 在 CWD 不可写时把相对路径锚定到 `data_dir()`；`engine::preflight_output` 在认证前写探针文件预检输出目录并打印实际路径，EROFS/EACCES/ENOENT 等 IO 错误直接快速失败不再重试 3 次。
  - **M5 修复（Python 行为对齐，实测同曲同参产物一致）**：补齐三处移植缺口——① `engine::song_codec_priority` 对齐 `core_downloader.py` 的 `[codec_song, aac-web, aac-he-web]` 回退链，曲目无 Atmos 时自动回退而非直接报错；② `widevine_cdm::WvdCdm::default_device` 内置 gamdl 3.9.1 的 Android Studio Virtual Device（`default.wvd`），无 `wvd_path` 时同样可完成 Widevine 许可交换；③ `hls.rs` 解析 `#EXT-X-MAP` 的 `BYTERANGE` 并仅取该区间作为 init（此前忽略导致整份 9.36 MB 媒体文件被当作 init 追加在 28 个分片前，产物时长/体积正好翻倍）。同机同 cookies 对照 `157522017`（`codec=atmos`）：Python 与 Rust 均落盘 275.807891 s / 9.0 MB AAC M4A，标签与歌词一致。`#EXT-X-MAP BYTERANGE` 仅对 Apple Music 歌曲类 web 播放列表生效（11 首抽样全部携带 `BYTERANGE="1124/1127@0"` 且 CDN 均返回 206 精确长度）；音乐视频使用独立 init `.mp4` 与 `.m4s` 分片、无 BYTERANGE，该修复不介入。`fetch_bytes` 另加 206/长度强校验，避免 CDN 忽略 Range 时静默产出坏文件。
  - **M5 修复（音乐视频 403 与 h265 回退）**：① mvod CDN 通过媒体播放列表 URL 上的 `accessKey` 授权分片，媒体播放列表内的分片/init URI 为相对路径且不带 query，直接请求全部 403；`hls::resolve_media_uri` 现对相对 URI 在无自身 query 时继承播放列表 URL 的 query（绝对 URI 保持原样），真网实测 MV 分片 200。② `engine::music_video_codec_priority` 对齐 `core_downloader.py` 的 `[codec_music_video, h265, h264]` 去重回退链，`h265` 不可用时自动改选 `h264` 并记录日志；`1726906324` 实测回退后落盘 264.991958 s / 342,279,031 B（h264 1920×1080 + aac 48 kHz 2ch），与 Python 版成功产物（264.991958 s / 342,622,138 B）时长精确一致。
  - **尚未实现**：系统托盘、自动更新 UI 与前端对原生文件选择命令的调用（当前设置页仍用手填路径）。
- **M6 打包与发布**：GitHub Actions 交叉编译（macOS arm64/x64、Windows、Linux）、代码签名/公证、体积与启动基准对比、v3.0 发布。

## 5. 关键风险与取舍

1. **Widevine CDM（已选 GPL-3.0 路线）**：`amdl-core` 已依赖 `widevine 0.2.0`（GPL-3.0，传递依赖 `widevine-proto`），与现状 Python 版依赖 GPL 的 `pywidevine` 一致。**遗留动作（发布 v3.0 前必须决策）**：仓库 `LICENSE` 为 Unlicense、`rust/Cargo.toml` 声明 MIT、`widevine` 为 GPL-3.0，三者对分发二进制不能同时成立；已新增 `rust/THIRD_PARTY_NOTICES.md` 记录依赖与三种处理选项（整体改 GPL-3.0 / 将 `widevine` 改为默认关闭的可选 feature / 仅分发源码），待项目所有者确认后落地。若日后需回到宽松许可，替换点是 `widevine_cdm.rs`（`WidevineCdm` trait 已隔离，其余模块不受影响）。
2. **实测踩坑（已修）**：`webplayback` 端点对 User-Agent 敏感——缺省 UA 返回 `failureType: 5002`，需带 `python-httpx/0.29.0`（或浏览器 UA）；短 PSSH（`data:;base64,...` 仅 16 字节 key id）需按 `WidevinePsshData` 手工编码（字段 1 varint=1，字段 2 bytes=key id）。
3. **yt-dlp 不可整体重写**：原项目用 yt-dlp 做 HLS 分段下载，Rust 侧用 `reqwest` + 自写 HLS 下载器替代；不追求兼容 yt-dlp 的 extractor 生态。
4. **Wrapper v2 服务**：外部依赖（`127.0.0.1:10020`，API 版本 `0.0.2`），Rust 只做 HTTP 客户端，协议简单、风险低。
5. **ammuxer 去 pyo3（已完成）**：`amdl-mux` 与 gamdl 的 `ammuxer` 保持同一算法实现，仅去掉 PyO3 绑定层；后续若上游 ammuxer 更新，可用同样方式重新同步。
6. **前端契约**：WS 消息类型（`status`/`progress`/`item_progress`/`parsing`/`subscribed`/`pong`）与 REST 载荷已在 M0 对齐并有测试覆盖。
7. **桌面壳同源加载（已选）**：Tauri 2 默认自定义协议（`tauri://localhost`）会让相对 `/api/*` 请求落空，因此改为 webview 直接加载内嵌 axum 的 `http://127.0.0.1:<随机端口>`，不改变前端任何代码；配套的 `Info.plist` 必须声明 `NSAllowsLocalNetworking=true`，且 `on_navigation` 白名单需校验端口后的分隔符以防伪装域名。代价是 webview 内默认 CSP 不注入、依赖 macOS ATS 本地例外。
8. **GUI 相对路径必须锚定（已修）**：打包应用不能以进程 CWD 解释用户配置的相对路径（macOS GUI 启动通常继承只读 `/`）。所有 `output_path`/`temp_path` 经 `paths::resolve_writable_dir` 解析，启动前写探针验证可写性；持久化设置建议存绝对路径（如 `~/Music/Apple Music`）。

## 6. 验收标准

- 同一份 `settings.json` 与 cookies 文件可直接被 Rust 版读取使用。
- 前端无需改动即可完成：提交任务、查看进度、取消任务、清理临时目录、保存设置。
- macOS arm64 DMG ≤ 15 MB，冷启动 ≤ 0.5 s：实测 **4.32 MB / 101 ms**，达标。
- 内存常驻 ≤ 50 MB：**未达标**——打包版主进程稳定后 RSS 约 108.6 MiB（WKWebView 相关 XPC 进程另计），主要来自 macOS WebKit 框架，与 Python 版 100 MB 级接近；收益主要体现在体积、启动与无需 Python 运行时，后续需在 M6 复核是否有 WebKit 内存调优空间。
- 与 Python 版并行跑同一歌单，输出文件数量、命名、标签、封面、歌词一致（待真实 `.wvd` 端到端执行）。

## 7. 当前可运行命令

```bash
cd rust
cargo test --workspace                      # 152 项单元测试（core 128 + mux 15 + server 6 + app 3）
AMDL_TEST_COOKIES=/path/to/cookies.txt cargo test -p amdl-core -- --ignored   # 9 项真网测试（其中 2 项另需 AMDL_TEST_WVD）
cargo run -p amdl-cli -- version            # amdl 2.5.2
cargo run -p amdl-cli -- paths              # 查看数据目录解析
cargo run -p amdl-cli -- deps               # 检查 ffmpeg/MP4Box/N_m3u8DL-RE（--install 触发自动下载）
cargo run -p amdl-cli -- serve --port 8000  # 启动 HTTP/WS 服务（NativeExecutor）
cargo run -p amdl-cli -- download "<歌曲/专辑/歌单/音乐视频 URL>" --cookies <cookies.txt> --output ./out [--audio-format mp3]
cargo run -p amdl-app                       # 启动 Tauri 桌面壳（内嵌随机回环端口服务）

# 打包（需 Tauri CLI 2：npm i -g @tauri-apps/cli@2，或 npx --yes --package=@tauri-apps/cli@2 tauri build）
cd crates/amdl-app && tauri build           # 产出 target/release/bundle/macos/*.app 与 *.dmg
```

### 已知未闭环项

- 用户提供自有 `.wvd` 的端到端回归：内置 gamdl 测试设备已跑通 Widevine 许可交换与解密（`157522017` 与 Python 版产物对齐）；自有设备文件路径待有设备时验证（ignored 测试 `AMDL_TEST_WVD`）。
- FairPlay Wrapper 路径（`WrapperApi` + `decrypt_and_mux_wrapper`）已接入下载链路并部署 wrapper-v2 0.0.2 完成 `/me` 协议真网验证；`/playback` 真网因 Apple ID 授权设备数已满（Apple 弹窗 "Device limit reached for this Apple Account."）返回 `502 playback_dispatch_failed`，待释放设备槽位后复跑。
- 艺人页（`/artist/`）与 `post`（上传视频）URL 已接入（默认首张主专辑，`--artist-auto-select` 选全部/指定类型；`quality_post=ask` 明确不支持交互选择）；本地桩单测覆盖完整，尚未做真网联调。
- 转码与依赖管理已闭环于 M4，Tauri 壳与同源前端对接已闭环于 M5；系统托盘、原生文件选择的前端接线、交叉编译与 v3.0 发布归 M5 尾项/M6。
- macOS 发布前需配置有效签名身份（`bundle.macOS.signingIdentity`），当前 bundle 仅 ad-hoc 签名；内存常驻 108.6 MiB 超过原定 50 MB 目标，见第 6 节。

## 8. 桌面体验升级：紧凑窗口、排版重做与 Apple ID / 资料库（同日）

- **窗口尺寸**：`amdl-app` 主窗口默认 `940×660`（最小 `760×540`，居中、可缩放），替换原 `1160×780 / 900×600`；常量 `MAIN_WINDOW_WIDTH/HEIGHT`、`MIN_WINDOW_WIDTH/HEIGHT`，并有单测约束默认尺寸保持紧凑且下限严格小于默认值。
- **应用内 Apple ID 登录**：`amdl-app` 新增命令 `apple_login` / `apple_logout` / `pick_save_path`。登录用独立 `WebviewWindow`（label `apple-login`，460×720，Safari UA）加载 `https://music.apple.com/login`，每秒轮询 `window.cookies()`，捕获 `media-user-token` 后经 `cookies::to_netscape` 写入 `data_dir()/apple-cookies.txt` 并回写 `settings.cookies_path`，随即关窗；关窗=取消（`cancelled`），300 s 超时（`timeout`），并发调用返回 `login_in_progress`。登出删除 `.apple.com` 域 webview cookie、删除受管会话文件并清服务端缓存。
- **远程来源 ACL**：Loopback 前端在 Tauri 视角属于 remote origin，自定义命令默认被拒。`amdl-app/build.rs` 改为 `try_build(Attributes::new().app_manifest(AppManifest::new().commands(&[…])))` 生成 `allow-<command>`，`capabilities/default.json` 增 `"remote": { "urls": ["http://127.0.0.1:*"] }` 与 6 条 `allow-*` 权限；前端通过 `window.__TAURI_INTERNALS__.invoke` 调用，无需 `withGlobalTauri`。
- **账号与资料库 API**（`amdl-server/src/library.rs`、`amdl-core/src/library.rs`）：
  - `GET /api/account` → `{logged_in, storefront?, subscription_active?, cookies_path?, reason?}`；`POST /api/account/logout` 注销并清缓存。
  - `GET /api/library/songs[?refresh=1]` → `{songs, total, storefront, cached}`。按 `limit=100` 分页，首页取 `meta.total` 后以 `buffered(4)` 保序并发拉取其余页；`library.rs` 归一化 `catalogId` / `url` / `previews[0].url` / 高分辨率封面。未匹配目录的上传曲目 `url`/`preview_url` 缺失，视为不可下载/不可试听。
  - `POST /api/library/export` `{format: csv|m3u8, path, ids?}` → 写出文件（CSV 带 UTF-8 BOM 与转义；M3U8 只含可下载曲目），路径相对时锚定 `data_dir()`。
  - 缓存：账号 60 s、资料库 300 s；`POST /api/settings` 成功即整体清空缓存（切换 cookies/账号立即生效）。
- **前端资料库页**（`src/frontend/app/components/library.tsx`）：未登录引导（登录 / 指定 cookies.txt）；已登录展示账号条、搜索（曲名/艺人/专辑）、排序、全选/多选、30 秒预览试听（底部 sticky 播放条 + 进度拖动 + 自动连播下一首可试听曲）、选中或全量 CSV / M3U8 导出（原生保存对话框）、批量下载到队列（合并当前设置为任务提交）。
- **排版与主题**：`globals.css` 追加 v3 样式层（`--panel-bg/--panel-border/--accent/--control-bg/...` token、`.panel`、`.page-header/.page-title/.page-subtitle`、`.segmented`、自定义 checkbox、`.icon-btn`、`.song-row`、`.player-bar`、`.search-box`、`.sort-select` 等）；侧栏收窄至 188 px 并重写（品牌区、导航选中红条、账号 chip、语言分段、主题切换）；下载/设置/队列页改为窄版居中 + 统一页头。注意 Tailwind v4 下文件末尾非 layer 的 `.input{width:100%}` 会压过工具类，需用专用类（`.sort-select`、`.field-label-row`）或内联尺寸。
- **验证**：`cargo test --workspace`：core 139 + mux 15 + server 10 + app 6 通过；`cargo clippy` 无 error，新增/改动文件零告警。真网（真实 cookies）：账号返回 `storefront=cn, subscription_active=true`；资料库 535 首（471 可下载、462 可试听，首次约 8–11 s，命中缓存后毫秒级）；CSV/M3U8 导出内容核对通过。`tauri build` 产出 `.app` 9.32 MiB / `.dmg` 4.45 MiB；覆盖安装 `/Applications` 后实测主窗口 941×661（居中），点击"登录 Apple ID"后 `apple_login` 拉起 461×721 登录窗并进入 cookie 轮询（日志 `waiting for Apple ID sign-in`），干净退出重启后默认显示新版下载页且侧栏账号 chip 显示 `Apple ID · 中国大陆`。
- **未闭环**：应用内登录的"人工完成一次 Apple 登录（扫码 / 2FA）→ cookie 落盘 → 资料库自动刷新"整链路需用户手动操作验证（cookie 过滤、写盘与缺 token 拒绝有单测覆盖）；API 不返回用户名/邮箱，账号 UI 仅显示 "Apple ID · 店铺 / 订阅状态"；资料库首次全量拉取约 8–11 s（有骨架屏，缓存 300 s）。

## 9. 全局播放器、状态持久化、曲库搜索与歌词（同日第二轮）

- **全局播放器**（新增 `src/frontend/app/player.tsx`）：`PlayerProvider` 挂在 `page.tsx` 顶层，持有唯一 `<audio>`；`PlayerBar` 作为主列底部 `.player-dock` 常驻。切页、提交下载任务都不再卸载播放器；`playTrack(song, list?)` 以当前过滤列表中可试听曲目建立队列（同曲不重建队列），上一首/下一首循环、`onEnded` 自动播下一首；`close` 清空队列并删除持久化键。
- **状态持久化**（localStorage）：
  - `amdl_player_v1`：`{track, queue, position, volume, lyricsOpen}`，播放中每 >2 s 及 `pagehide/beforeunload` 写入；重载时恢复曲目、队列、音量、歌词抽屉开合与播放进度（`onLoadedMetadata` 时 seek），**不自动播放**（遵守浏览器自动播放策略，属有意的取舍）。
  - `amdl_page_v1`：最后访问页面，`?page=` 深链优先。
  - `amdl_library_view_v1`：`{mode, search, catalogQuery, sortBy, sortDir, selected, catalogSelected}`，切换页面与重载后保留视图状态。
  - `amdl_library_cache_v1`：上次成功的资料库快照 `{songs, storefront}`。组件挂载时同步读取并立即渲染列表，后台再 `fetchAccount → loadLibrary(false)` 刷新；仅在确认登出或注销时清除。刷新期间列表保持显示（修复：原 `!libLoading && songs.length > 0` 门控会让后台刷新时整列表消失，只余页头）。
  - 服务端 TTL 同步放宽：账号 60 s → 600 s、资料库 300 s → 1800 s，避免重挂资料库时重复抓开发者 token（4–13 s）。
- **曲库搜索（不再限于资料库）**：
  - 后端 `GET /api/catalog/search?term=&limit=`（`limit` 限 1–50，默认 25；空 `term` 直接返回空且不触网）。匿名可用：无会话时 `AppleMusicApi::create(Some(storefront), "zh-CN", None, None)`，storefront 取资料库/账号缓存，否则 `"cn"`。
  - 新增 `AppleMusicApi::search_songs`、`library::search_catalog_songs` 与 `normalize_catalog_song`（catalog id 取 `playParams.id` 或 `item.id`，同时作为 `id` 与 `catalog_id`；缺失 `url` 时回退 `https://music.apple.com/{sf}/song/{cid}`）。
  - 前端资料库页新增「搜索曲库」分段页签：350 ms 防抖、可取消、空查询显示提示、错误可重试、结果行可直接试听/下载；曲库模式不提供 CSV/M3U8 导出（导出只针对资料库）。
- **歌词**：
  - 后端 `GET /api/lyrics?id=<数字catalogId>`（非 1–32 位纯数字 → 422 `invalid_song_id`），响应 `{id, plain, synced, has_lyrics}`；提取逻辑 `library::song_lyrics` 复用 `lyrics_ttml_from_song + parse_ttml(ttml, Lrc)`。仅缓存正结果（空结果多为上游偶发缺失，不应粘住整个 TTL）。
  - 前端右侧 `.lyrics-drawer` 抽屉：在 `lyricsOpen && track.catalog_id` 时懒加载并做会话内 Map 缓存；优先 `plain`，否则从 `synced` 的 LRC 去时间戳回退；展示 loading / 失败 / 无歌词三态；开合状态随播放器持久化。
  - 复用 `Caches.catalog_api`（`Mutex<Option<(Instant, AppleMusicApi)>>`，TTL 1800 s）与 `Caches.lyrics`（TTL 3600 s），`Caches::clear()` 一并清空。
- **排序**：在原有 默认/曲名/艺人/专辑/时长 基础上增加升序/降序切换（默认排序时禁用方向按钮）；库模式本地排序（`Intl.Collator` / 时长差），曲库模式对返回结果同样生效；切换搜索/排序/模式时可见条数重置为 100。
- **下载不打断体验**：`handleDownload` 提交任务后不再跳转到下载页，只 toast「已加入下载队列：N 首」；资料库列表不重载，试听不中断。
- **代为决策（用户授权"对我这个工具合理就行"）**：
  1. 应用内 Apple ID 登录整链路以现有单测 + 匿名回退为准，不再为"人工完成扫码/2FA"做额外自动化验证；未登录时曲库搜索与试听/歌词仍可用。
  2. 账号 UI 只显示 `Apple ID · 店铺 / 订阅状态`（API 不返回用户名/邮箱）。
  3. 资料库首次全量拉取 8–11 s 的体验以「缓存快照 + 骨架屏 + 延长服务端 TTL」缓解，不改为分页懒加载。
- **验证**：
  - `cargo test --workspace`：176 passed / 10 ignored / 0 failed（core 152 含 10 项真网 ignored、mux 15、server 13、app 6）；`cargo clippy --workspace --all-targets` 无 error，本轮改动文件零告警。
  - 真网：`/api/catalog/search?term=周杰伦 晴天` 返回 5 首（`晴天 535824738`、`晴天 (Live) 1485220317`、`花海`、`稻香` 等，均 `has_lyrics=true`）；`/api/lyrics?id=535824738` 返回 `plain` 617 字 / `synced` 1029 字；`/api/lyrics?id=6843855162`（尘埃）`plain` 248 字。
  - 无头 Chrome（CDP，940×660）端到端：资料库 100 行 → 试听《尘埃》（`paused=false`）→ 歌词抽屉 21 行 → 切下载页仍播放且抽屉保留 → 回资料库 100 行、缓存 535 首 → 搜索「晴」+ 按曲名+降序（2 行，方向按钮 title「切换排序方向 · 降序」）→ 行内下载：页面停留资料库、列表 100 行不变、音频继续播放、toast 与 `/api/tasks` 各出现 1 条并最终 `completed` → 硬刷新：行 100、缓存 535、`sort=title`、dock 恢复《尘埃》于 0:15 暂停、歌词抽屉重开并加载 21 行 → 切「搜索曲库」搜「周杰伦 晴天」得 30 行结果。
  - 排查记录：此前"返回资料库后 `.song-row` 为 0"一是后台刷新隐藏列表的真实缺陷（已修），二是测试脚本连接了占用 9333 端口的旧无头 Chrome（旧构建）造成的假象，已让脚本退出时强制关闭浏览器。
- **未闭环 / 后续**（已在第 10 节全部解决）：歌词为静态逐行展示，未做逐句高亮滚动；曲库搜索结果不持久化（切回资料库再回来需重新输入）；`lyricsOpen` 恢复依赖曲目仍有 `catalog_id`。

## 10. 收尾：逐句高亮滚动、曲库结果持久化、无歌词 ID 的恢复兜底

- **歌词逐句高亮 + 自动滚动**（`player.tsx`、`globals.css`）：
  - `parseLrc` 解析服务端 `synced`（`[mm:ss.xx]text`）为 `{time, text}[]`；优先渲染带时间戳的逐行歌词，`plain`/去时间戳文本仅在无 `synced` 时作为静态回退。
  - `activeLine` 由 `currentTime + 0.15s` 落到最后一句已开始的歌词；当前句 `.lyrics-line.is-sync.is-active`（加粗、提亮、轻微放大），其余句半透明弱化。抽屉滚动容器在活动句变化时将其平滑居中（`scrollTo`）；用户滚轮/触摸后 2.5 s 内暂停自动滚动，避免抢阅读。
- **曲库搜索结果持久化**（`library.tsx`）：新增 `amdl_catalog_cache_v1` `{query, songs, ts}`，TTL 10 分钟。切换「我的资料库 / 搜索曲库」页签或整页刷新后按同一 `query` 直接命中缓存（不闪骨架屏、不再请求），过期后自动重新搜索并刷新缓存；原 `catalogSelected` 勾选仍由 `amdl_library_view_v1` 保存。
- **无 `catalog_id` 的恢复兜底**（`player.tsx`）：`lyricsIdFor(track)` 先取 `catalog_id`，缺失时回退为纯数字 `track.id`（1–32 位，与后端校验一致）。恢复的 `lyricsOpen=true` 若对应曲目无任何可用 id，则在恢复后自动关闭歌词抽屉并把持久化值改回 `false`，歌词按钮随之禁用，不再出现误导性的“暂时没有歌词”。
- **验证**（无头 Chrome CDP，940×660，真网）：
  - 歌词：曲库搜「晴天 Live」播放 `535913714`（56 行 LRC）→ 将播放位置分别设为 0.5 / 8.0 / 13.5 / 25.2 s，高亮行依次为第 0 / 1 / 2 / 5 句（「今天來這邊…」「這個 其實…」「因為 Um…」「所以 等一下…」）；把歌词容器压到 96 px 复测，活动句从第 3 句推进到第 5 句时 `scrollTop` 由 131 变为 182，高亮行保持在可视区内。
  - 曲库缓存：搜索「周杰伦 晴天」得 30 行并写入缓存（约 16.9 KB）；切到「我的资料库」再切回「搜索曲库」，129 ms 内直接显示 30 行、无骨架屏、无 `aria-busy`；整页刷新后仍为 30 行、查询词保留、首行「晴天」。截图核对高亮/弱化与恢复后的抽屉。
  - 恢复兜底：删除 `catalog_id` 但保留数字 `id` 的曲目刷新后歌词抽屉仍打开并加载 56 行；改为 `id="i.UNMATCHED"` 且无 `catalog_id` 刷新后抽屉关闭、`amdl_player_v1.lyricsOpen=false`、歌词按钮禁用。
  - `npm run build` 通过；Rust 无改动（沿用 176 passed / 10 ignored）；重新 `tauri build` 并覆盖安装 `/Applications`。

## 11. 完整曲目播放（方案 A）、歌词加速与 CENC 解密修复（同日第三轮）

- **问题**：登录且订阅有效的账号，播放走 Apple API 的 `previews[0].url`（固定 30 秒未加密 AAC），而下载走 `get_stream_info → HLS → Widevine 解密 → 封装` 得到完整曲目；两者数据源不同导致"能播的只有 30 秒、下载却完整"。另歌词首次加载约 4 秒（每次抓 developer token + 上游 `extend=lyrics,albums` 的重接口）。
- **方案 A：播放前准备完整音频**（新增 `rust/crates/amdl-core/src/playback.rs`、`rust/crates/amdl-server/src/playback.rs`）：
  - `POST /api/playback/prepare {id}`：校验 1–32 位纯数字 id 后，复用现有下载管线（HLS → Widevine license → CENC 解密 → 封装）将整首 AAC 写入 `data_dir()/playback-cache/{id}.m4a`；若 `library::catalog_api` 已有登录会话（`media_user_token.is_some()`）则直接复用，避免每次都重建客户端抓 token。响应 `{id, url: "/api/playback/audio/{id}?v=<mtime_ms>", cached, bytes}`。
  - 码率固定尝试 `[SongCodec::AacWeb, SongCodec::AacHeWeb]`，**不读取用户配置的 `codec_song`**（配置为 `atmos` 时得到 6 声道 EC-3、约 27.8 MB、60 s 后失败）；`format not available` 自动切换下一档；可重试错误（HTTP / 响应体 / 429 / 5xx）重试 1 次、间隔 1 s 并 `tracing::warn!`。
  - 准备串行化（`tokio::sync::Mutex`）避免并发重复下载；工作目录 `.work-{id}-{uuid}` 无论成败都清理；空文件不算命中。
  - `GET /api/playback/audio/{id}`：`tower_http::services::ServeFile` 支持 Range（实测 206 + `Content-Range`），`Content-Type` 为 `application/octet-stream` 或空时修正为 `audio/mp4`，供 `<audio>` 拖动进度；`DELETE /api/temp` 一并清空 `playback-cache`。
  - 前端（`player.tsx`、`service.tsx`）：`PlayerContextValue` 新增 `preparing` 与 `source: "full" | "preview" | null`；`preparePlayback()` 期间显示「正在准备完整音频…」、播放键切换 `.spinner`（`@keyframes amdl-spin`）、进度条禁用且总时长 `--:--`；成功后加载 `/api/playback/audio/{id}?v=…` 并标记「完整播放」；失败回退 `preview_url` 并 toast「完整音频准备失败，已切换为 30 秒试听」，无 `preview_url` 时提示具体错误；`preview` 时标记「试听 30 秒」且进度上限 30 s，副标题仅在试听态追加「正在试听」。abort 旧准备请求（`prepareAbortRef` + `playSeqRef`）与恢复位置 `pendingSeekRef`（完整曲目恢复可超过 30 s）均在重写中处理。
- **歌词加速**：
  - 新增轻量 `AppleMusicApi::get_song_lyrics`（`GET /v1/catalog/{sf}/songs/{id}?include=lyrics`），不再拉 `extend=lyrics,albums` 的重响应。
  - 服务端 `lyrics_for_song` 查询顺序改为 内存缓存（TTL 1 h，仅正结果）→ 磁盘缓存 `data_dir()/lyrics-cache/{id}.json`（TTL 7 天，校验 `has_lyrics`，命中回填内存）→ 上游；`CATALOG_API_TTL` 1800 s → 6 h；服务启动与保存设置后后台 `library::warm_catalog_api` 预热 catalog 客户端。
  - 前端 localStorage `amdl_lyrics_v1` `{ [id]: {ts, data} }`（TTL 7 天，最多 80 条，仅存正结果，按 `ts` 淘汰）；`lyricsCatalogId` 变化即预取（抽屉未打开也取），当前曲稳定 1.2 s 后预热队列下一首歌词；打开抽屉命中缓存直接渲染。
  - 实测：首次正歌词 4.03 s → 0.62 s（已预热）；服务重启后磁盘缓存命中 0.002 s；内存缓存 0.0006 s；端到端打开歌词抽屉 22 ms、38 行、无 loading 文案。
- **关键修复：Widevine CENC 解密用了错误密钥**（`rust/crates/amdl-mux/src/media.rs`）：
  - 现象：方案 A 首次准备成功写出 `9,279,642` 字节 `.m4a`，但 Chrome 报 `PIPELINE_ERROR_DECODE`（`size=123 is_key_frame=1 encrypted=0`）、`ffmpeg` 大量 `Number of bands (45) exceeds limit (35)` / `Prediction is not allowed in AAC-LC`、`afconvert` 报 `'bada'`；CLI 标准下载产物同样不可解码。
  - 根因：`aac-web`（`28:ctrp256`）流的初始化分段 `stsd entry_count=1`，首段 `tfhd flags=0x020018` 未带 `sample_description_index`（默认 1），经 `saturating_sub(1)` 后所有样本 `desc_index=0`；而 `decrypt_track_hex` 在 `use_single_content_key=false` 时把索引 0 映射到 `DEFAULT_SONG_DECRYPTION_KEY`、索引 1 才映射 license 返回的 `track_key`，导致整首流从未使用 Widevine 内容密钥。用 `openssl enc -aes-128-ctr` 分别解首样本对照：license key 解出 `21000340681b...`（AAC-LC CPE 起始 `001`，`esds` ASC=`1210`），内置默认 key 解出 `a6e9050055...`（非法语法）。
  - 修复：抽出纯函数 `build_key_map(use_cenc, use_single_content_key, desc_indices, track_key)`：`use_cenc || use_single_content_key` 时所有样本描述均映射 `track_key`；仅非 CENC 的旧路径保留 `0→DEFAULT / 1→track_key`。新增 2 个单测覆盖两种映射。修复后 CLI 重新下载《晴天》`ffmpeg -v error -i … -f null -` 零错误，`ffprobe` AAC 44.1 kHz 双声道 269.79 s（9,453,859 bytes），`afinfo` 正常识别。
- **验证**：
  - `cargo test --workspace`：core 146 passed / 10 ignored、mux 17、server 18、app 6，0 failed；`cargo clippy -p amdl-mux -p amdl-server -p amdl-core --all-targets` 无 error，本轮新增代码零告警；`npm run build` 通过。
  - 真网端到端（CDP 无头 Chrome 940×660，清空 `playback-cache` 冷启动）：
    1. 点击《痴心绝对》：先进入 `正在准备完整音频…`（spinner、播放键 disabled、进度条不可拖、`--:--`、无音频 src）→ 切到 `/api/playback/audio/1530519464?v=…`，时长 262 s、`paused=false`、`currentTime=0.31`，徽标「完整播放」；拖到 `121.4 s` 继续播放。
    2. 歌词：打开抽屉前 `amdl_lyrics_v1` 已预取 `[1530519464, 1783262985]`，打开抽屉 22 ms 出现 38 行且无加载态；下一首《大悲咒》（29:45）时长 1786 s、歌词 169 行；全曲缓存 9.28 MB / 60.0 MB。
    3. 下一首：`sawPreparing=true`，冷准备《大悲咒》24.7 s 后完整播放（时长 1786 s）。
    4. 刷新恢复：`paused=true`、`duration=1786`、`srcWaitMs=1`，不自动播放；`position=0.4`。
    5. 回退：CDP 拦截 `/api/playback/prepare` 返回 502，点击《尘埃》53 ms 内切到 `AudioPreview` 地址，toast「完整音频准备失败，已切换为 30 秒试听」，徽标「试听 30 秒」、进度 0:30、`paused=false`。无 `preview_url` 的《车站 (Live)》则显示准备失败错误提示。
  - 修复影响面：`amdl download --codec aac-web` 的 CLI 下载产物由此同时恢复可播放（此前该路径同样解出损坏 AAC）。
- **未闭环 / 取舍**：完整播放首次准备耗时取决于曲目长度与网络（4 分钟曲约 4.6–5 s、30 分钟曲约 25 s），目前仅按 `{id}.m4a` 全量缓存、无容量上限与 LRU 淘汰（可通过「清除缓存」`DELETE /api/temp` 或设置保存清理）；歌词缓存只存正结果，上游偶发缺失时仍会回源。

## 12. SQLite 持久化与曲库搜索分页（同日第四轮）

- **问题**：持久化分散在浏览器 `localStorage`（`amdl_library_cache_v1`、`amdl_catalog_cache_v1`、`amdl_view_v1`、`amdl_lyrics_v1`）与服务端零散 JSON 文件（`lyrics-cache/*.json`），重启或换浏览器即丢失；曲库搜索前端硬编码 `searchCatalog(term, 30)`，只能显示 30 条。
- **SQLite 存储层**（新增 `rust/crates/amdl-core/src/db.rs`，依赖 `rusqlite 0.32` `bundled`）：
  - 数据库文件 `data_dir()/amdl.db`，WAL + `synchronous=NORMAL` + `busy_timeout=5s`；`Store` 由 `Mutex<Connection>` 保护，建表幂等。
  - 表：`meta`（`last_storefront`）、`songs`（按 id 保存完整 `LibrarySong` JSON，供各表关联还原）、`catalog_search_pages`（`storefront, query_key, offset` → `fetched_at, item_count`）、`catalog_search_items`（`position → song_id`）、`search_history`（`term, result_count, searched_at`，毫秒单调递增，每 storefront 保留最近 50 条）、`library_state` / `library_songs`（资料库快照）、`lyrics`（`song_id → payload, fetched_at`）。
  - `AppState` 新增 `db: Arc<Store>`；`AppState::new` 在非测试构建打开 `data_dir()/amdl.db`（失败回退内存库并告警），单元测试固定使用独立内存库，不触碰用户数据目录。
- **曲库搜索分页（30 → 最多 200 条）**：
  - 实测 Apple `/v1/catalog/{sf}/search` 的 `limit` 上限随 token 在 25/50 之间变化（超限报 400），但支持 `offset`，每页 25 条最多翻到 offset 200（8 页共 200 条）。服务端固定按 25 条对齐分块，并行抓取缺失块（`search_catalog_songs_page`），每块写入 SQLite，6 小时 TTL；大范围查询命中缓存时不构建 `catalog_api`、不触网。
  - `GET /api/catalog/search?term=&limit=&offset=`：`limit` 默认 50、最大 200；`offset >= 200` 直接返回空页；响应新增 `offset/limit/has_more/next_offset/cached`；短块（<25 条）视为结果集末尾，后续块不再请求；过期块刷新失败时回退旧块并告警；只有 fresh 短块会截断后续块请求。
  - 新增 `GET /api/catalog/search/history?limit=` 与 `DELETE /api/catalog/search/history`；`offset == 0` 的成功搜索写入历史（`result_count` 取已展示到的位置）。
  - 前端 `searchCatalog(term, limit, offset)` 默认 50；`library.tsx` 移除 `amdl_catalog_cache_v1` 及本地 catalog 缓存逻辑，首次请求 50 条，底部显示「已显示 N 条」+「加载更多」（`next_offset` 续页、按 id 去重、切换查询时序列保护）；曲库模式直接展示全部已加载条目（不受本地 `PAGE_SIZE=100` 截断），资料库模式保留本地 100 条分页。
  - 空查询时展示「最近搜索」`chip-btn` 列表（点击回填查询），支持「清除」；`i18n` 新增 `catalog_load_more / catalog_loading_more / catalog_shown / catalog_recent / catalog_clear_recent`（中英）。
- **资料库与歌词迁移到 SQLite**：
  - 资料库：成功抓取后 `save_library` 落库；`load_library(false)` 命中 30 分钟内快照直接返回（重启后同样生效）；上游刷新失败且非鉴权错误（401/403/`Invalid`）时回退 SQLite 快照并标 `cached=true`；`POST /api/account/logout` 清空 `library_state/library_songs`。
  - 歌词：查询顺序改为 内存（1h）→ SQLite `lyrics`（7 天，仅 `has_lyrics=true`）→ 旧版 `data_dir()/lyrics-cache/{id}.json` 兼容读取并导入 SQLite → 上游；正结果写回内存与 SQLite；旧的 `write_disk_lyrics_in` 已移除。
- **实测**：
  - 冷搜索「晴天」4 页（`limit=50` × offset 0/50/100/150）各 0.46–0.83 s，累计 200 条且 id 全部唯一；SQLite 写入 200 songs / 8 pages / 200 items；重复请求与服务重启后 offset 0/50/150 均在 ~10 ms 内返回且 `cached=true`；offset 200 直接空页（不再联网）。
  - 浏览器端到端（无头 Chrome 940×760）：输入「晴天」→ 50 条（`已显示 50 条` + 加载更多）→ 依次 100/150/200 条（每次 84–86 ms，均命中 SQLite），200 条时按钮消失；刷新后自动恢复曲库页签与查询，50 条 + 加载更多恢复用时 412 ms；清空输入出现「最近搜索：晴天」chip，点击回填搜索，点击「清除」后 chip 与服务端历史接口均为空；`pageErrors` 为空。
  - `cargo test --workspace`：core 152 passed / 10 ignored（新增 db 测试 6 个）、mux 17、server 22（新增 SQLite 歌词/搜索缓存/分页聚合/历史测试 4 个）、app 6，0 failed；`npm run build` 通过；新增/修改代码 clippy 无告警。
- **未闭环 / 取舍**：`library.tsx` 仍保留 `amdl_library_cache_v1`（首屏直出优化）与 `amdl_lyrics_v1`（歌词预取），服务端 SQLite 已成为权威持久层；两处前端缓存仅作加速，后续可逐步移除。搜索缓存按查询+storefront 累积，暂无容量上限/淘汰（历史仅保留 50 条）。

## 13. 账号状态快照：启动即显示已登录（同日第五轮）

- **问题**：每次冷启动打开应用，账号区先显示「未登录 / 正在检查…」并等待 1 次 Apple Music 上游校验（实测 ~0.6 s 以上），冷网络下更久；状态无法跨进程保持。
- **SQLite 快照**（`rust/crates/amdl-core/src/db.rs`、`rust/crates/amdl-server/src/library.rs`）：
  - `Store` 新增 `delete_meta(key)`；`meta` 表使用 `account_status` 键保存 `{"cookies_path", "checked_at", "payload"}`，`ACCOUNT_SNAPSHOT_TTL_SECS = 30 天`。
  - 仅接受 **同一 cookies_path**、年龄在 `0..=TTL` 内、且 `logged_in == true` 的快照；命中时在响应中加 `cached: true`。鉴权失败（401/403）时同时清内存缓存与快照；`logout` 清 DB 快照、内存缓存、库内快照与 cookies 文件。
- **读取顺序与单飞**：
  - `Caches` 新增 `account_lock: Arc<tokio::sync::Mutex<()>>`，`account_status` 走 `单飞锁`，查询顺序为：内存缓存 → SQLite 快照（命中即返回 `cached:true` 并在后台 `tokio::spawn` 复验刷新）→ 实时校验上游。
  - `warm_account` 在 `serve_listener` 启动与 `save_settings` 后预热（与 `warm_catalog_api` 并列），把首屏敏感路径提前。
  - 前端 `service.tsx` 的 `AccountStatus` 增加 `cached?: boolean`；`cached:true` 时每 2.5 s 轮询一次直到拿到非 cached 的校验结果，期间账号区显示「正在检查登录状态…」；`account.checking` 文案保留。
  - 登录成功写 `data_dir/apple-cookies.txt` 并 `settings.merge_and_save({ cookies_path })`。
- **验证**：`cargo test --workspace` 通过；`amdl-core` db 测试（新增 `delete_meta` 往返）6 个、`amdl-server` library 测试 13 个（新增 `account_snapshot_only_serves_fresh_matching_signed_in_payload`）；真实服务冷启动 `/api/account` ~0.6 s 并写入快照，重启后首响应 0.00075 s 返回 `cached:true`。

## 14. Apple Music 风格视觉重构（同日第六轮）

- **目标**：把整个桌面端按 macOS Apple Music 的观感重塑（「只是多了下载功能的 Apple Music」），不改变功能、API 与状态逻辑，不引入新依赖。
- **设计系统**（重写 `src/frontend/app/globals.css`，约 2200 行）：
  - Tokens：`--accent:#fa2d48`、`--content-bg`（亮 #fff / 暗 #171719）、毛玻璃 `--sidebar-bg/--dock-bg/--drawer-bg`、语义色（暗 `#30d158/#ff9f0a/#ff453a`，亮主题加深为 `#1d8f3e/#b25000/#d70015` 以保证小字对比度）、控件/分段控件/滑轨变量；`color-scheme` 与 `@media (prefers-reduced-transparency)` / `(prefers-reduced-motion)` 适配。
  - 外壳：`.am-shell/.am-body/.am-main/.am-page-host/.content-surface/.page-wrap(.is-narrow)`；`layout.tsx` 移除 Geist，改为系统字体栈（-apple-system / SF Pro / PingFang SC），`user-select:none`，标题 `Apple Music`。
  - 组件类：药丸按钮 `.btn-primary/.btn-secondary/.btn-sm/.icon-btn/.link-btn`；36 px 圆角输入 `.input/select.input`；16 px 复选框；`.segmented`；iOS 风格 `.switch`（`role="switch" aria-checked`，开态 accent 轨道）；`.badge-*`；`.panel/.card/.empty-state/.skeleton`。
  - 各页 hero：`.hero/.hero-art`（红/蓝/橙/紫/灰渐变 `art-red/blue/orange/purple/gray`）+ `.eyebrow + .page-title/.hero-title + .hero-sub + .hero-actions + .hero-side`；侧边栏重构为毛玻璃分组导航（媒体资料库 / 下载），底部账号芯片 `.account-chip`（头像、Apple ID / 未登录、店与订阅状态）、中/EN 分段、主题按钮与版本行。
  - 资料库：搜索框 + 排序 + 方向按钮；自适应列宽 `--song-cols`（1020 px 隐藏专辑列、800 px 隐藏艺人列）；行内 `.art-button` 悬停播放/当前行 `.equalizer` + `data-current` 高亮；骨架屏 `.table-skeleton`；曲库搜索页签使用蓝色 hero 与最近搜索 `chip-btn`。
  - 下载 / 队列 / 设置：`.download-grid` 双列卡片、`.tag-input` chip 输入；`.task-card` 状态图标（running/pending/completed/failed 各色 `data-status`）、进度条、可展开日志（`maxHeight` 过渡 + `.log-panel`）；`.settings-card/.settings-row`、`.settings-advanced-summary` 详情展开、`DepRow` 依赖检查状态与安装指南页（`.install-grid` 三列）。
  - 播放器与歌词：底部全宽毛玻璃 `.player-dock`（主题色渐变 `.player-dock-bg`）、`.player-play-btn`、`input.progress-range` 用 `--range-pct` 线性渐变填充；歌词抽屉 `.lyrics-drawer`（近不透明背景 + 顶部主题色 `.lyrics-glow` + `.lyrics-hero` 曲目信息）、逐句高亮 `.lyrics-line.is-sync.is-active` 与自动居中滚动保持。
  - Toast 改为 macOS 通知样式（`.toast-stack/.toast-bubble` + `@keyframes toast-in`）；新增依赖安装指南页样式。
- **修复：水合不一致（React #418）**：
  - 原因 1：`ThemeProvider`/`I18nProvider` 在 `useState` 初始化时读取 `localStorage`，第二次启动首屏与静态 HTML 不一致；改为服务端默认值（`dark`/`zh`）首屏渲染，挂载后再从 `localStorage` 与 `/api/settings` 恢复；`layout.tsx` 增加首屏前内联脚本预设 `data-theme` 防止闪色。
  - 原因 2：`library.tsx` 首屏直接渲染 `amdl_library_cache_v1` 缓存；改为挂载后再展示缓存（`useIsoLayoutEffect` 门控 + 与 SSR 一致的骨架占位）。
- **验证**：
  - `npm run build`（Next 16 静态导出）通过；`cargo test --workspace` 通过（core 152 / 10 ignored、mux 17、server 23、app 23 等，0 failed）。
  - 无头 Chrome（CDP，1440×900）检查浅色/深色、中/英文、已登录/未登出全页面（资料库、曲库搜索、下载、队列、设置、安装指南、播放器、歌词抽屉）：控制台零异常、无横向溢出；重新载入多次无 hydration 报错。
  - 重新 `tauri build` 并用 `ditto` 覆盖安装 `/Applications/Apple Music Downloader.app`。

## 15. 下载物可达性与 macOS 桌面特性（同日第七轮）

- **问题**：默认输出目录 `./Apple Music` 相对数据目录（`~/Library/Application Support/AppleMusicDownloader/Apple Music`）解析，从 Finder 启动后很难找到产物；链接只能手工粘贴，无法从文件导入或导出清单；macOS 原生菜单栏缺失、WKWebView 内 ⌘C/⌘V 不生效、标题栏不是 Apple Music 风格；任务提交时记录的 `output_path` 未随 `/api/tasks` 返回。
- **核心层**（`rust/crates/amdl-core/src/task.rs`）：`TaskInfo` / `TaskState` 新增 `output_path: String`（提交时从 `DownloadOptions.output_path` 复制，`to_info` 透传，删除任务前一直保留）。
- **桌面壳新增命令**（`rust/crates/amdl-app/src/lib.rs`、`build.rs` `AppManifest::commands`、`capabilities/default.json` `allow-*`）：
  - `open_output_folder(path?) -> String`：复用 `resolve_output_dir`（空 → settings `output_path`、默认 `./Apple Music`；`~` 展开；相对路径锚定 `data_dir()`，与 `paths::resolve_writable_dir` 语义一致）→ `create_dir_all` → macOS `open` / Windows `explorer` / 其他 Unix `xdg-open`，返回解析后的绝对路径供 UI 提示。
  - `reveal_path(path) -> String`：目录直接打开；文件 macOS `open -R` 选中、Windows `explorer /select,`、Linux 打开父目录；路径已不存在时回退打开最近的已存在父目录。
  - `pick_import_file() -> Option<{path, content}>`：原生文件选择器过滤 `txt/csv/m3u8/m3u`，8 MB 上限，去 UTF-8 BOM、lossy 解码；`write_text_file(path, content) -> String`：空路径报错、自动建父目录、写入并返回路径；`set_menu_locale(locale)`：按语言重建菜单并 `app.set_menu`。
- **原生菜单栏**（`build_app_menu` / `menu_labels` / `menu_action` / `dispatch_menu_event`）：
  - 菜单：应用（About、设置… `⌘,`、Services、Hide/Hide Others/Show All、Quit）、文件（新建下载 `⌘N`、导入链接… `⌘I`、打开下载文件夹 `⇧⌘O`）、编辑（Undo/Redo/Cut/Copy/Paste/Select All —— macOS 文本输入必需）、显示（资料库 `⌘1`、新建下载 `⌘2`、下载队列 `⌘3`、设置 `⌘4`、切换浅色/深色外观 `⇧⌘T`、全屏）、播放（播放/暂停 `⇧⌘P`、上一首 `⌥⌘←`、下一首 `⌥⌘→`、显示/隐藏歌词 `⇧⌘L`；⌘←/→ 被 macOS 文本光标保留故改用 Option+Cmd+方向键）、窗口（Minimize/Zoom/Close/Bring All to Front）、帮助（依赖安装指南）。
  - 中/英两套标签，启动时读 `settings.language` 构建；同一动作在多处出现时用不同菜单 ID（`settings_app` / `download_view` / `settings_view`），`menu_action` 统一映射到 `open_downloads/new_download/import_urls/library/queue/settings/play_pause/previous/next/toggle_lyrics/toggle_theme/install_guide`。
  - 事件派发：`on_menu_event(dispatch_menu_event)` 取 `event.id().0` → `window.eval("window.dispatchEvent(new CustomEvent('amdl-menu', { detail: \"<action>\" }))")`，失败仅 `tracing::warn!`。
- **叠加式标题栏（仅 macOS）**：`WebviewWindowBuilder` 增加 `title_bar_style(TitleBarStyle::Overlay)` + `hidden_title(true)`（`traffic_light_position` 需要 decorations，与 Overlay 冲突未使用）；加 `core:window:allow-start-dragging`；页面在 Tauri + Mac 环境下首屏前由 `layout.tsx` 内联脚本给 `<html>` 加 `is-tauri-macos`（同在 Tauri 内加 `is-tauri`），CSS 为 `.sidebar-brand` 预留 42 px 顶部空间并把 `.page-wrap` 顶部内边距调到 30 px；`.sidebar-brand` 设 `data-tauri-drag-region="deep"`（Tauri drag.js 对按钮等交互元素自动放行），不再依赖对 WKWebView 无效的 `-webkit-app-region: drag`。
- **前端桌面桥接**：
  - 新增 `src/frontend/app/desktop.ts`：Tauri 命令封装（`openOutputFolder`、`revealPath`、`pickImportFile`、`pickSavePath`、`writeTextFile`、`setMenuLocale`）；纯函数 `extractAppleMusicLinks`（逐行扫描、跳过 `#EXTM3U/#EXTINF` 等注释行、支持 CSV 引号/裸域名 `music.apple.com/...`、剥离尾部标点、协议小写化、去重保序）、`mergeLinkText`、`linksToM3u8`/`linksToText`；`saveLinkFile`（桌面走原生保存对话框 + `write_text_file`，浏览器回退 Blob 下载）；`useFolderActions`（统一 Toast 反馈：`已打开：{path}` / `在访达中显示` / 桌面限定提示）；`navigateTo` 派发 `amdl-navigate`。
  - 新增 `DesktopBridge.tsx`（挂在 `PlayerProvider` 内、`page.tsx` 传入当前页）：监听 `amdl-menu` → 打开文件夹、导航（`amdl-navigate`）、播放器 `toggle/prev/next/setLyricsOpen`、主题 `toggle`、`import_urls` 选文件 → 解析 → 合并到 `sessionStorage.amdl_pending_urls`；若当前已在下载页则派发 `amdl-import-urls` 即时回填，否则写 `amdl_import_notice` 并跳转下载页由页面挂载后提示；`locale` 变化时调用 `set_menu_locale`。`page.tsx` 监听 `amdl-navigate` 切换 `active`。
- **界面落地**：
  - 下载页：hero 右侧「打开下载文件夹」；链接卡片头部标题 + 计数徽标，下方「支持歌曲 / 专辑 / 歌单 / 音乐视频」提示与两枚等宽按钮「导入链接」「导出链接 ▾」（下拉：导出为 M3U8 播放列表 / 导出为文本文件 (.txt)，点击外部或 Esc 关闭）；输出目录行新增文件夹图标按钮（打开表单当前目录）；非 Tauri 环境下导入回退到隐藏 `<input type=file>`，导出回退 Blob 下载。
  - 队列页：hero 新增「打开下载文件夹」；已完成/失败/已取消任务卡右侧新增「打开文件夹」（传 `task.output_path`，tooltip 显示原始输出目录）。
  - 设置页：高级设置「输出目录」行在「浏览」旁新增文件夹图标按钮。
  - 侧边栏：底部账号芯片下方新增「打开下载文件夹」。
  - 资料库：导出按钮改为带图标的「导出 CSV / 导出 M3U8」；`Toast` 组件扩展 `ToastAction`（`success/error/info` 第二参数，动作 Toast 停留 6.5 s），资料库导出成功与下载页导出成功均可一键「在访达中显示」。
  - i18n 新增中英键：`common.open_folder/open_folder_short/opened_folder/open_folder_failed/reveal_file/revealed/reveal_failed/desktop_only`、`download.import_links/import_links_hint/export_links/export_links_hint/export_as_m3u8/export_as_txt/import_empty/import_done/import_none_new/import_failed/export_empty/export_done/export_failed/hint_types`、`queue.open_folder`。
- **940 宽度排版联动修复**：`.page-wrap` 小屏断点 900 → 980（22 px 边距）；下载网格列比 1.12/0.88 → 1.05/0.95；链接卡按钮移出头部后「Apple Music 链接 / Account & Output」不再换行；`.dl-card-head` 允许换行并右对齐按钮；`.dl-card { overflow: visible }` 防止导出下拉被 `.panel` 裁剪；`.dl-card select.input` 12.5 px + 26 px 右内边距，使「LRC (Standard)」完整显示。
- **验证**：
  - `cargo test -p amdl-app -p amdl-core --lib`：amdl-app 9 passed（新增 `output_dir_resolution_handles_relative_absolute_and_defaults`、`menu_labels_are_localized_and_actions_are_mapped`、`write_text_file_creates_parent_and_writes_content`），amdl-core 152 passed / 10 ignored，0 failed；`cargo clippy -p amdl-app --all-targets` 本 crate 零告警。
  - `npm run build` 通过；无头 Chrome（CDP，940×660 / 1440×900 / 760×540，亮/暗、中/英）29 项断言全过：导入混合 CSV/M3U8 文本（3 条去重后链接，忽略 `#` 注释、裸域名补 `https://`、CSV 引号剥离，二次导入提示 `No new links (3 already in the list)`）、导出 M3U8 文件内容校验、下拉菜单不越界且点击外部关闭、`amdl-menu` 事件驱动主题切换与队列/设置/安装指南/下载页导航、各页无横向溢出、控制台零异常；无 Tauri 环境点击打开文件夹显示桌面限定提示。
  - 用伪造 token 提交任务验证 `/api/tasks` 返回 `output_path: "./Apple Music"`，队列 failed 卡片显示「Open Folder」且不溢出；设置高级区输出目录行出现文件夹图标按钮。
  - 重新 `tauri build`，退出旧进程后 `ditto` 覆盖安装 `/Applications/Apple Music Downloader.app` 并启动冒烟（进程存活、菜单构建无报错）。
- **未闭环 / 取舍**：原生菜单点击、Finder 打开与标题栏拖拽只能在真实 macOS 应用里手动体验（无头浏览器仅验证前端桥接与提示）；任务完成时未额外推送可操作 Toast（仅任务卡按钮）；`toggle_lyrics` 在无歌词曲目时静默忽略；打开下载文件夹传入的是当前表单的 `output_path`（若为相对路径由壳按 `data_dir()` 解析）。

## 16. 整体代码审阅后的全量修正（同日第八轮）

- **语言语义拆分（P0）**：`settings.language` 回归单一职责（仅 Apple Music 下载元数据语言 en-US/zh-CN/ja-JP/ko-KR）；新增 `ui_language` 控制界面文案与原生菜单栏。`I18nProvider` 只读 `ui_language`（缺省时兼容旧 `language` 一次），切换语言只 POST `{ui_language}`，不再修改 `language`；设置页拆出「界面语言」与「下载元数据语言」两行；`amdl-app` 初始菜单读 `ui_language`，`set_menu_locale` 直接接收 `zh`/`en`。补齐英文 `library.catalog_subtitle`，`t()` 改用 `replaceAll`。
- **路径解析收敛（P0）**：`amdl-core::paths` 提供纯函数 `resolve_user_path(raw, base)` 与 `expand_tilde`，统一 `~`、`./`、绝对路径与相对路径锚定；删除带写探针副作用的 `resolve_writable_dir_with`，`resolve_writable_dir` 锚定 `data_dir()`，`ensure_writable_dir` 显式调用。`amdl-app`、`export_library`、`DownloadOptions::output_root()` 共用该实现；移除 `run()` 中进程级 `set_current_dir`。`TaskInfo` 新增 `output_dir`（提交时解析出的绝对路径），队列页优先使用，避免设置/CWD 变化后定位漂移。
- **全局拖拽区（P0）**：`page.tsx` 在 `.am-shell` 顶部常驻 `.am-window-drag`（`data-tauri-drag-region="deep"`），仅 `.is-tauri-macos` 显示，覆盖没有侧边栏的依赖安装指南页；清理 CSS 中重复的 `.sidebar-brand` 与残留的 `-webkit-app-region`。
- **链接解析修复与测试（P0）**：抽出纯模块 `links.ts`，改用主机白名单（`music.apple.com` 及子域）+ 起始边界判定 + ASCII/全角标点裁剪，修复 `。`/`，` 被吞入 URL、`notmusic.apple.com` 被误修正的问题；新增 `npm test`（Node `--experimental-strip-types`）：`links.test.ts`、`utils.test.ts`、`menu-contract.test.ts`（校验 Rust 与前端菜单动作字符串一致）。
- **桌面壳模块化与契约（P1）**：1077 行 `lib.rs` 拆为 `menu.rs` / `fs_ops.rs` / `dialogs.rs` / `auth.rs` + 270 行协调层。菜单 ID 与动作映射集中在 `ACTION_BY_ID`，`MENU_ACTIONS` 与 `desktop.ts` 的 `MENU_ACTION` 由契约测试锁定；菜单事件派发失败时入队、菜单同步时重放，防止页面加载前点击丢失；`set_menu_locale` 在配置未变时跳过重建；新增 `set_menu_state(has_track, has_lyrics)` 控制播放菜单项启用状态。
- **命令边界、文件管理器与通知语义（P1）**：以单一 `save_text_file(default_name, extensions, content)`（原生保存对话框 + 写入）替代暴露任意路径写的 `write_text_file`；`pick_*` 五个命令统一走 `dialogs.rs::pick_file`；`library.tsx` 经 `desktop.ts::pickSavePath` 调用而非直连 `tauriInvoke`。`open_output_folder` / `reveal_path` 改为 async + `spawn_blocking` + `spawn()` 非阻塞；`reveal_path` 目标不存在时逐级向上寻找最近已存在祖先并返回实际打开的目录；Windows `explorer /select,` 拆为独立参数；桌面错误文案改为中文。
- **安全与可靠性（P1/P2）**：桌面启动生成随机 API token，经 `WebviewWindowBuilder::initialization_script` 注入 `window.__AMDL_TOKEN__`（URL/HTML 均不含）；`layout.tsx` 首屏脚本包装 fetch/WebSocket 自动附带 `x-amdl-token` / `?token=`；`AppState.allowed_host` 对所有 `/api/*` 校验 Host/Origin，阻断 DNS rebinding。`write_session_cookies_to` 改为唯一临时文件 + 直接 `rename` 原子替换（Windows 回退删除后重命名）。`clean_temp` 移入 `spawn_blocking`；`SERIAL_TASK_CONCURRENCY` 显式命名并注释与选项内 `max_concurrent_downloads` 的区别；`snapshot_status` 不再重复广播 2000 行日志。
- **前端状态收敛与组件拆分（P1/P2）**：新增 `AppStoreProvider` 统一管理后端设置（300 ms 防抖保存、账号变更刷新）与待发送链接（sessionStorage 仅作崩溃恢复），消除下载页/设置页重复 fetch/save 与 `amdl-import-urls` / `amdl_import_notice` / `amdl-navigate` 之外的多套跨页机制；设置页依赖进度仅在存在 `downloading/extracting/winget` 时轮询。`playerUtils.ts`、`components/TrackArtwork.tsx`、`components/LyricsDrawer.tsx`、`libraryUtils.ts`、`components/LibraryBits.tsx` 从巨型组件中拆出；`ToastProvider` 记忆化 context value。
- **验证**：`cargo test --workspace` 全通过（app 11、core 153/10 ignored、mux 17、server 24，0 failed）；`cargo clippy -p amdl-app -p amdl-server --all-targets` 两 crate 零告警；`npm test` 8/8、`npm run build` 通过；无头 Chrome（CDP，940×660 / 1440×900 / 760×540，亮/暗、中/英）22 项断言全过，含 `ui_language` 与 `language` 分离、全局拖拽区、链接导入边界、菜单事件、设置双语言控件、绝对 `output_dir` 展示、零横向溢出与零控制台异常；`tauri build` 并覆盖安装 `/Applications/Apple Music Downloader.app` 冒烟确认菜单与 Overlay 标题栏。

## 17. 本地歌曲曲库与「播放器为主体 + 下载为增量」（同日第九轮）

- **需求纠偏**：此前「导入导出」实现的是链接清单与线上曲库 CSV/M3U8，播放器只走在线 `prepare → /api/playback/audio` 缓存，从不读取下载完成的磁盘文件。本轮把软件主体改造为 Apple Music 式本地播放器，下载只是新增曲目的入口；「导入/导出歌曲」指真正的音频文件。
- **核心层（`amdl-core`）**：新增 `local_library.rs` 与 SQLite `local_tracks` 表（`Store` 增加 `list_local_tracks/upsert_local_track/delete_local_track` 等方法），引入 `lofty 0.26` 读取 MP4/M4A/MP3/FLAC/WAV/OGG/Opus 内嵌标签与时长，路径 SHA-256 前 16 位作稳定 ID；自动扫描下载目录与任务 `output_dir` 做增量同步；导出按 `艺术家 - 标题.ext` 安全命名并复制原始字节；按扩展名白名单识别音频、允许提取内嵌/同名封面。`Cargo.toml` 增加 `lofty`、`sha2`。
- **服务端（`amdl-server`）**：新增 `local_library.rs` 与 6 个端点：`GET /api/local/tracks`（自动同步）、`DELETE /api/local/tracks/{id}`、`POST /api/local/import`、`POST /api/local/export`、`GET /api/local/audio/{id}`（支持 Range 206 与 `audio/*` Content-Type）、`GET /api/local/artwork/{id}`；均受统一 `auth_middleware` 的 token + Host/Origin 校验保护。媒体 URL 由 `mediaUrl()` 附带 `?token=` 供 `<audio>`/`<img>` 使用。
- **桌面壳（`amdl-app`）**：`dialogs.rs` 新增 `pick_audio_files`（多选音频，使用 `pick_output_dir` 兼作导入文件夹/导出目标），`build.rs`、`capabilities/default.json` 与自动生成的 `permissions/autogenerated/pick_audio_files.toml` 同步；原生菜单新增「导入歌曲…」「导出歌曲…」「本地音乐」（`import_songs` / `export_songs` / `local_music`，快捷键 CmdOrCtrl+Shift+I / CmdOrCtrl+Shift+E / CmdOrCtrl+1，显示菜单原 1–4 顺延为 2–5），主窗口默认尺寸从 940×660 调整为 1180×780。
- **前端**：新增 `components/localMusic.tsx`（Apple Music 风格本地音乐首屏：搜索、排序、全选、导入文件/导入文件夹/导出所有或所选、单曲播放/在访达中显示/单曲导出/移出曲库、空态与刷新）。`player.tsx` 与 `playerUtils.ts` 引入 `source: "local" | "full" | "preview"`、`isLocalTrack()`，本地曲目直接 `mediaUrl(audio_url)` 从磁盘播放并显示「本地文件」徽标，在线曲目保留解密缓存与 30 秒试听回退。`page.tsx` 默认页改为 `local`，侧边栏「资料库」分组首项为「本地音乐」；`queue.tsx` 在任务完成/失败状态变更时派发 `amdl-local-library-changed` 使新下载歌曲自动出现；`DesktopBridge.tsx` 与 `desktop.ts` 联动原生导入/导出/导航事件；`i18n.tsx` 补齐中英 `local.*` 与 `nav.local` 键；`playerUtils.test.ts` 与 `menu-contract.test.ts` 锁定本地曲目判定与菜单契约。
- **验证**：`cargo test --workspace` 全通过、`cargo clippy -p amdl-app -p amdl-server --all-targets` 零告警；`npm test` 11/11、`npx tsc --noEmit`、`npm run build` 通过；端到端脚本（真实 ffmpeg 生成的带标签 M4A + 无头 Chrome CDP，1180×780）12 项断言全过：401/403 鉴权、lofty 读取「晴天 / 周杰伦 / 叶惠美 / 2043ms」、Range 206 字节一致、导出复制字节一致、首屏「本地音乐」与歌曲行渲染、无横向溢出、点击播放后 `<audio>` 从 `/api/local/audio/{id}?token=` 加载真实时长并推进、零控制台异常。`tauri build --bundles app` 后 `ditto` 覆盖安装 `/Applications/Apple Music Downloader.app`，实测桌面进程鉴权 401（无 token）/ 403（伪造 Host）。
- **未闭环 / 取舍**：原生菜单逐项点击、文件选择对话框与 Finder 弹窗需真实应用手动确认；非 Tauri 浏览器环境导入/导出仅提示桌面限定；`pick_output_dir` 复用为「导入文件夹」与「导出目标」，语义上可进一步拆分为独立命令。

## 18. 行操作按钮重叠、本地歌词与全屏播放页（同日第十轮）

- **行操作按钮重叠修复**：`localMusic.tsx` 每行有 4 枚操作按钮（播放、在访达中显示、导出、移出），但共享的 `--song-cols` 只给 `.row-actions` 分配 72 px（按资料库 2 枚按钮设计），导致按钮向左溢出压住时长列。新增 `.table-panel.is-local` 独立列宽（末列 122 px）并将行内图标缩至 28 px，同时补齐 1020/800 px 断点；`.row-time` 禁止换行、`.row-actions` 设 `min-width: 0`。
- **本地歌词读取（下载即带歌词）**：下载引擎把同步歌词写成与音频同名的 `.lrc/.srt/.ttml` 边车文件，但此前 `LocalTrack.has_lyrics` 只看 `catalog_id` 与内嵌 `USLT`，本地播放时歌词抽屉直接关闭。核心层新增 `find_sidecar_lyrics`、`lyrics_for_track`、`srt_to_lrc` 与 `embedded_lyrics`；`sync_tracks` 与 `import_paths` 在边车歌词晚于音频出现（或旧曲库升级）时自动刷新 `has_lyrics`；服务端新增 `GET /api/local/lyrics/{id}` 返回与 `/api/lyrics` 一致的 `{id, plain, synced, has_lyrics}`。前端 `fetchLocalLyrics` + `player.tsx` 本地曲目优先读边车/内嵌歌词、缺省回退在线歌词并预热队列下一首；`hasLyrics` 改由实际歌词内容决定，原生「显示歌词」菜单随之启用。
- **全屏「正在播放」页面**：新增 `components/NowPlaying.tsx`，`PlayerContext` 增加 `nowPlaying/setNowPlaying`。点击底部播放栏空白区或曲目区（按钮/滑块除外）打开，Esc、收起按钮或点击背景关闭；页面含动态专辑色调渐变、大封面与光晕、曲名/艺人/专辑、进度与音量、同步歌词（当前行高亮、点击行跳转）与播放队列切换、浅/深主题适配；`.is-tauri-macos` 为红绿灯预留 84 px 顶栏空间。底部 `.player-track` 改为语义化按钮以支持键盘访问。
- **验证**：`cargo test --workspace` 全通过、`cargo clippy -p amdl-app -p amdl-server --all-targets` 零告警；`npm test` 11/11、`npx tsc --noEmit`、`npm run build` 通过；无头 Chrome CDP（1180×780 / 940×660，亮/暗）15 项断言全过：边车歌词 API 与 `has_lyrics`、4 按钮不与时长重叠（`time.right=989.0 < actions.left=1003.0`）、真实磁盘播放、歌词开关启用、点击播放栏打开播放页并显示 3 行本地同步歌词、点击歌词跳转与高亮、队列标签、Esc/关闭按钮、控件不误触播放页、无横向溢出与零控制台异常；亮/暗两套播放页截图核对背景不透出底层内容。

## 19. Atmos / ALAC 双密钥解密损坏排查与深修（同日第十一轮）

- **现象与取证**：用户下载的「电台情歌」（`07 电台情歌.m4a`，莫文蔚《做自己》）只播放到约 13 秒即卡住。实测文件时长 248.423 s、7764 个 3072 字节 E-AC-3 sample，容器索引（stsz/stco）完全正确；第 0–467 帧（0–14.976 s）同步字 `0b77` 合法，第 468–7763 帧（7296 帧）同步字全部丢失、开头恒为 `f8 56 76 95 1a 4c 0e 40…`；`ffmpeg` 全量解码 389 条 E-AC-3 错误，首个错误 14.944 s，与 WebKit 预缓冲后的 13 s 卡顿吻合。其余 4 首 AAC 文件正常。
- **根因**：Apple Music 的 Atmos / ALAC 增强 HLS 是**双密钥流**——加密中间流（17 个 moof/mdat 分片）第 1 分片（468 帧 ≈ 15 s）`tfhd` 无 `sample_description_index`，使用 stsd desc 0 的 `DEFAULT_SONG_DECRYPTION_KEY` + constantIV `01fd9a…` 预取密钥；后续 16 个分片声明 `desc_index=2`（desc 1），使用 constantIV `d6e6ea…` 的 FairPlay 正式授权密钥。本应用未配置 wrapper-v2，`DecryptPlan` 优先选了 Widevine 预取密钥解密全部分片，且 `build_key_map` 的 `|| use_cenc` 泛化把所有描述映射到同一个 key；用默认密钥 + IV1 解密恰好复现出坏文件中的 `f8567695…`。
- **修复**：
  - `amdl-core/src/download.rs`：`DecryptPlan` 改为在 `stream.fairplay_key` 存在时优先走 FairPlay wrapper（双密钥流），无 wrapper 时 fail fast 并进入 codec 回退链，不再浪费流量下载后产出坏文件；新增 `validate_decoded_audio`，用 `ffmpeg -v error -f null -` 对最终文件做解码校验（ffmpeg 不可用时跳过）。
  - `amdl-core/src/engine.rs`：`wrapper_from_env()` 通过 `AMDL_WRAPPER_URL` / `AMDL_WRAPPER_DECRYPT_HOST` / `AMDL_WRAPPER_DECRYPT_PORT` 接入 wrapper-v2 并注入 `DownloadContext`；`is_format_unavailable` 扩展覆盖 wrapper 缺失与解码校验失败，回退链路给出明确原因日志。
  - `amdl-mux/src/media.rs`：修正 `build_key_map` 只对「单描述 CENC」泛化 license key，恢复双描述 cbcs 的 desc 0 默认密钥 / desc 1 正式密钥区分；新增 `validate_output_audio`，在 mux 完成后按 stsz/stco 校验 EC-3 每 sample 的 `0x0B77` 同步字（坏帧 > 1% 即报错），`decrypt_and_mux_hex` 与 `decrypt_and_mux_wrapper` 均接入。
  - 前端 `settings.tsx`：Dolby Atmos 选项标注「需 wrapper-v2」，选中时显示双密钥与自动回退说明。
- **验证**：`cargo test --workspace` 全通过（新增 `build_key_map` 双密钥与 EC-3 同步校验单测、`is_format_unavailable` 回退单测），新增代码 clippy 零告警；`npm test` 11/11、`tsc --noEmit`、`npm run build` 通过；真实重下复现确认 atmos 无 wrapper 时自动回退 `aac-web`（日志说明原因）、产出文件 248.46 s / 0 解码错误；用户坏文件已备份后替换为该完整版本，同名 `.lrc` 与 `Cover.jpg` 保留。

## 20. Atmos 原版配置闭环：持久化 wrapper 设置与一键部署（同日第十二轮）

- **问题**：此前 wrapper-v2 只从 `AMDL_WRAPPER_*` 进程环境变量读取，macOS 从 Finder / Dock 启动 `.app` 不继承 shell 导出，导致即便本机跑起 wrapper、GUI 下载仍会回退 AAC；且用户缺少可复现的部署与登录流程。
- **核心层与服务端**：`settings.rs` 新增 `WrapperConfig` / `wrapper_config()` / `wrapper_config_from()`，持久化 `wrapper_enabled` / `wrapper_url` / `wrapper_decrypt_host` / `wrapper_decrypt_port` 优先于环境变量（字符串与数字端口均兼容）；`engine.rs` 改为 `wrapper_from_settings()`。`amdl-server/src/wrapper.rs` 新增 `GET /api/wrapper/status` 与 `POST /api/wrapper/test`，只读探测 `{url}/me`，返回 version 兼容性、认证态、`runtime.playback_ready` 与中文诊断，受统一 token + Host/Origin 鉴权保护（401 / 403 冒烟通过）。
- **前端**：`service.tsx` 扩展 `FormState` 与 `WrapperStatus`；`settings.tsx` 新增「Dolby Atmos 原版 · Wrapper v2」区块（启用开关、HTTP 地址、解密 TCP Host/Port、检测连接、状态灯与版本/登录提示），Atmos 编码项旁直接显示就绪状态；`howToInstallDependencies.tsx` 追加四步 Atmos 配置指引。
- **一键部署**：`scripts/setup-atmos-wrapper.sh` 固定检出上游 `glomatico/wrapper-v2` tag `0.0.2`（与本项目 0.0.2 协议一致；git clone 失败时回退源码归档），检查 Docker / jq / unzip，按 CPU 选 `arm64-v8a` 或 `x86_64`，提取并校验 Apple Music 3.6.0-beta build 1109 原生库，写 `.env`（HTTP 8080 / TCP 10020）并 `docker compose up -d --build`，等待 `/health` 就绪后交互式登录（凭据仅经 stdin 发送，不落盘），最后把地址与 `codec_song: "atmos"` 原子写入 `~/Library/Application Support/AppleMusicDownloader/settings.json`。
- **验证**：`cargo test --workspace` 全通过（新增 `wrapper_config` 与 `/me` 探测单测），`cargo clippy -p amdl-app -p amdl-server --all-targets` 零告警；`npm test` 11/11、`tsc --noEmit`、`npm run build` 通过；隔离数据目录端到端验证「未配置 → 探测 mock 0.0.2 authenticated 就绪 → 保存后状态接口自动就绪」；`tauri build --bundles app` 后 `ditto` 覆盖安装 `/Applications/Apple Music Downloader.app`。
- **仍需用户亲自提供**：Docker Desktop 安装（需管理员授权）、合法取得的 Apple Music Android 3.6.0-beta build 1109 安装包、Apple ID 登录与 2FA。上游 1.x 已改为 Temari `/context` + `/key` 协议，与本项目 0.0.2 客户端不兼容，故锁定 0.0.2 tag。

## 21. macOS 原生 Atmos 替代：native-lite 直连与本地 AES 解密（同日第十三轮）

- **背景与结论**：用户要求不依赖 Linux/Docker 的原生替代。核查 `AVContentKeySession`（不导出明文 AES 密钥）、`CoreFP.framework`（8 个混淆符号、无公开密钥导出接口）与 Music.app 私有 FairPlay SAP（受签名 entitlement 保护）后，确认 macOS 私有 FairPlay 不能直接替代；但上游 `AMDL-Web/native-lite` 通过兼容加载器在 **macOS arm64 宿主进程内直接加载 Apple Music Android arm64 库**（无 Docker / Linux VM / QEMU / chroot），`/key?format=aes128cbc` 返回经验证的 AES-128-CBC `(key, iv)`，可用于本地硬件 AES 解密。已在本机 macOS 27.2.1 arm64 实测加载全部 22 个 Android 库并创建 native context。
- **核心层**：新增 `native_lite.rs`（`NativeLiteClient`：`/status` `/token` `/key?format=aes128cbc` `/m3u8`，`probe()` 要求 `capabilities.key=true` 且 `music_token` 非空）；`settings.rs` 新增 `native_lite_config()` / `native_lite_config_from()`（持久化 `native_lite_enabled`、`native_lite_url`，默认 `http://127.0.0.1:12340`）；`amdl-mux` 新增 `decrypt_and_mux_native_key(key_hex, iv_hex, ...)`，以 native 返回的 IV 覆盖 `tenc` constant IV，复用 `build_key_map`（desc0 预取默认 key、desc1 正式内容 key）与 EC-3 同步字校验；`download.rs` 的 `DecryptPlan::FairPlay` 优先走 native HTTP 取 `(key, iv)` 并在本地 AES 解密，无 native 时回退 wrapper-v2 TCP；`engine.rs` 优先探测 native，就绪时不再初始化 wrapper。
- **服务端与前端**：`amdl-server/src/native.rs` 新增 `GET /api/native/status`、`POST /api/native/test`，受统一 token + Host/Origin 鉴权保护；`settings.tsx` 新增「Dolby Atmos 原版 · macOS 原生」区块（开关、地址、检测连接、Apple ID/区域/密钥格式状态），Wrapper v2 降级为跨平台备选；`howToInstallDependencies.tsx` 的 Atmos 指南改为原生四步。
- **一键脚本**：`scripts/setup-atmos-native.sh`（install/login/start/stop/status/uninstall）固定 `runtime-0bc770ff5288`，下载 `native-runtime-darwin-arm64.zip` 并校验 `.sha256` 与 `SHA256SUMS`，清 quarantine，交互 `--login`（密码不回显、不落盘），经 launchd `com.amdl.native-lite` 常驻 127.0.0.1:12340，原子写入应用设置。未登录时原生服务不监听端口，脚本会明确提示先登录。
- **验证**：`cargo test --workspace` 全通过（新增 native-lite 客户端、设置、`/api/native/status` 探测单测），`cargo clippy -p amdl-app -p amdl-server --all-targets` 零告警；`npm test` 11/11、`tsc --noEmit`、`npm run build` 通过；mock 端到端验证「未连接 → 探测就绪 → 保存后自动生效」及伪造 Host 403/无 token 401；临时 HOME 从零验证下载、SHA-256 校验、解压与交互登录提示；`tauri build --bundles app` 后覆盖安装 `/Applications/Apple Music Downloader.app`（v2.5.2）。
- **仍需用户亲自完成**：运行 `bash scripts/setup-atmos-native.sh` 并输入本人 Apple ID、密码与 2FA（凭据仅发往本机原生服务，不经过本软件 HTTP 接口）。

## 22. 内置 macOS 原生 Atmos 引擎：应用内生命周期与登录（同日第十四轮）

- **背景**：用户要求把 native-lite 集成进软件本身而非外挂脚本 + 连接。纯单进程 FFI 不可行（上游是独立 C++ Mach-O + Android arm64 guest loader，无可链接 SDK，且 AGPL-3.0 组件静态并入会带来合规负担）；改为把官方校验过的运行时完整打进 `.app/Contents/Resources/native-lite`，由主程序自行管理进程与登录，用户侧不再有外挂脚本、launchd 或手动连接。
- **资源打包**：`rust/crates/amdl-app/resources/native-lite/`（68 MB 解压，含 `native-lite-server`、`runtime/` 22 个 Android arm64 库、`certs/`、`notices/` AGPL 与第三方许可）通过 `tauri.conf.json` 的 `bundle.resources` 打包进 app；目录 gitignored，`scripts/fetch-native-runtime.sh` 固定 `runtime-0bc770ff5288` 并做压缩包 SHA-256 + `SHA256SUMS` 双重校验供干净检出复现。
- **服务端**：新增 `native_embedded.rs::NativeSupervisor`，由 `AppState.native` 持有：定位 `current_exe()` 所在 `.app/Contents/Resources/native-lite`，会话目录 `data_dir()/native-session`（权限 700），按需在随机 loopback 端口启动 helper 并把实际地址写回设置；新增 `POST /api/native/login`、`POST /api/native/login/2fa`、`POST /api/native/logout`，走上游 `--authenticate` 协议（stdin JSON 凭据、stdout `twoFactorRequired` / `authResult`、`2fa.txt`），凭据不落盘；`/api/native/status` 与 `/api/native/test` 增加 `bundled` / `signed_in` 字段，`save_settings` 保护运行中的内置端口不被旧表单覆盖，`serve_listener` 退出时终止子进程。
- **前端**：设置页新增内置 Apple ID 登录 / 2FA / 退出表单、只读内置地址与状态灯；安装指南改为「已内置，只需设置页登录」。外部远程/自定义 `native_lite_url` 与 `native_lite_embedded: false` 仍可切回外部模式；`AMDL_NATIVE_EXTERNAL=1` 可强制禁用内置。
- **验证**：`cargo test --workspace` 全通过、`amdl-app`/`amdl-server` clippy 零告警、`npm test` 11/11、`tsc --noEmit`、`npm run build` 通过；mock `native-lite-server` 端到端验证「未登录 → 密码错误 400 → 2FA 登录 → 自动拉起随机端口 → 状态就绪 → 设置防覆盖 → 退出并杀掉 helper」；`tauri build --bundles app` 产 79.23 MiB，`.app/Contents/Resources/native-lite` 内 `SHA256SUMS` 校验通过；覆盖安装后无 token 401 / 伪造 Host 403 正常。
- **用户操作**：打开软件 →「设置 → Dolby Atmos 原版 · macOS 原生」→ 输入 Apple ID 与密码（及 2FA）→ 看到「✓ 已就绪」即可下载 Atmos 原版。

## 23. 设置页一键切换「内置原生 ⇄ 远程服务」（同日第十五轮）

- **需求**：用户希望在设置页一个按钮直接切换 Atmos 解密引擎的内置原生与远程模式，无需手工改多个开关/地址。
- **服务端**：`amdl-server/src/native.rs` 新增 `POST /api/native/mode`（`{"mode": "bundled" | "remote", "remote_url"?: "..."}`），纯函数 `apply_mode` 原子调整 `native_lite_embedded` / `native_lite_enabled` / `native_lite_url` / `wrapper_enabled`，并把外部 native-lite 地址暂存到 `native_lite_remote_url`，切回远程时自动恢复；切到远程时调用 `NativeSupervisor::pause()` 停掉内置 helper 但保留已缓存 Apple ID 会话，切回内置可免登录续用；`/api/native/status` 与 `/api/native/test` 一并返回切换后状态。
- **路径修复**：`NativeSupervisor::bundled_server()` 此前只找 `native-lite/native-runtime/native-lite-server`，而 `bundle.resources` 实际布局为 `native-lite/native-lite-server`，导致打包后的 `.app` 识别不到内置引擎；现同时兼容两种布局。
- **前端**：`settings.tsx` 在「Dolby Atmos 原版 · macOS 原生」顶部增加当前模式徽章与一键按钮「⇄ 切换到远程服务 / ⇄ 切换到内置原生」，切换后重新拉取设置与两端探测状态，远程未配置地址时给出填写提示；顺手修正误用的 `--warning` 变量为 `--warn`。
- **验证**：`cargo test --workspace` 全通过（新增模式切换往返与 loopback 判定单测），`amdl-server` clippy 零告警；`npm test` 11/11、`tsc --noEmit`、`npm run build` 通过；隔离数据目录实测「初始内置 → 一键远程 → 一键内置」设置与状态联动正确，无 token 401 正常。

## 24. 一次登录：内置原生引擎自动同步 media-user-token 给主程序（同日第十六轮）

- **需求**：设置页已有 Apple ID + 2FA 登录内置原生引擎，不应再让用户去浏览器导出/导入 `cookies.txt`。
- **可行性依据**：`NativeLiteClient::token()` 返回的 `music_token` 是 Apple Music Android 客户端 music user token；现有 `AppleMusicApi::create_from_wrapper()` 已把 wrapper 的同类 `music_user_token` 直接作为 `media-user-token` 请求 `music.apple.com`，因此两者同构。
- **新模块 `amdl-server/src/session_sync.rs`**：
  - `native_music_token(url)` 从 `/token` 取 `music_token` 与 `region`；
  - `validate_web_token()` 先以 `AppleMusicApi::create(..., Some(token))` 打一次 `account info` 校验，失败则不落盘、不覆盖用户已有 cookie；
  - `write_web_cookies()` 原子写入 `data_dir()/apple-cookies.txt`（Netscape 格式，0600），更新 `settings.cookies_path` 与 `cookies_source: "native"`，清空 account/library/catalog 缓存；
  - `clear_synced_session()` 仅在 `cookies_source == "native"` 时清理，用户自导入 cookie 不受影响。
- **触发点**：`/api/native/login` 与 `/api/native/login/2fa` 成功后自动同步并把 `cookie_sync` 附在响应里（同步失败不阻断 Atmos 登录）；服务启动时若 `should_sync_on_startup()` 为真（此前由原生同步、或本地没有可用网页 cookie）后台恢复；新增 `POST /api/native/sync-session` 手动重新同步；`/api/native/logout` 联动清理原生同步的网页 cookie；`save_settings` 在用户改 `cookies_path` 为自定义文件时清除 `cookies_source` 标记。
- **前端**：`FormState` 增加 `cookies_source`；登录提示区分同步成功/失败；原生登录区块与 `cookies_path` 行显示「已同步到主程序」徽章，并提供「↻ 重新同步登录态」按钮。
- **验证**：`cargo test --workspace` 全通过（新增 token 读取/校验与 Netscape 往返单测），`amdl-server` clippy 零告警；`npm test` 11/11、`tsc --noEmit`、前端构建通过；隔离实例 mock `/token` 冒烟验证假 token 被 Apple 403 拒绝时返回明确错误且用户导入的 `cookies_path` 未被覆盖，无 token 401。真实 token 需本人 Apple ID 登录实测。

## 25. 删除「新建下载」页与链接导入导出，格式设置并入设置页（同日第十七轮）

- **需求**：用户对「新建下载」页（粘贴 Apple Music 链接 + 导入/导出链接）无需求，要求整页删除，把格式设置挪进设置页；此前已纠偏导入导出应指真实音频文件，链接导入导出无用。
- **前端**：
  - 删除 `components/download.tsx`、`components/TagInput.tsx`、`links.ts`、`links.test.ts`，并从 `package.json` 测试脚本移除 `links.test.ts`。
  - `page.tsx` / `sidebar.tsx` 移除 `"download"` 页面与导航（侧边栏「下载」分组下仅保留「下载队列」）；旧 `localStorage.amdl_page_v1 === "download"` 自动回落默认本地音乐页。
  - `settings.tsx`「格式」分区补上 `audio_format`（不转换/MP3/WAV/M4A/OGG）；歌词格式 `synced_lyrics_format`、`cookies_path`、`output_path` 原已在设置页。
  - `appStore.tsx` 精简为纯设置存储（移除 `pendingUrls`/`importFromText` 与 sessionStorage 缓存）；`desktop.ts` / `DesktopBridge.tsx` 移除 `NEW_DOWNLOAD`、`IMPORT_URLS`、`PENDING_URLS_KEY`、`saveLinkFile`、`pickImportFile`、`saveTextFile`；`localMusic.tsx` 空态按钮改为跳转资料库。
- **Rust / 原生菜单**：`menu.rs` 删除「新建下载」「导入下载链接…」菜单项与 `MENU_ACTION_NEW_DOWNLOAD`/`MENU_ACTION_IMPORT_URLS`（视图快捷键顺延为 ⌘3 下载队列、⌘4 设置）；`dialogs.rs`、`build.rs`、`lib.rs`、`capabilities/default.json` 清理不再使用的 `pick_import_file` 与 `save_text_file` 命令及权限，保留真实音频导入导出与打开下载文件夹。
- **验证**：`cargo test --workspace` 38 项全通过，`amdl-app`/`amdl-server` clippy 零告警；`npm test` 7/7、`tsc --noEmit`、前端生产构建通过；Rust 与前端菜单动作契约测试保持同步。

## 26. 侧边栏丰富化、 Apple Music 风格/性能优化与 macOS 深度适配（同日第十八轮）

- **侧边栏与账户入口修复**：此前底部 `account-chip` 点击被写死 `onNavigate("library")`，现改为展开账户弹窗（网页资料库状态 + Atmos 内置原生引擎状态 + 「管理 Apple ID 登录」直达设置页 `data-settings-anchor="account"`），支持点击外部与 Esc 关闭。侧边栏新增「播放列表」分区（正在播放入口、最近播放 Top 4 快捷曲目，点击即播）、「快捷操作」分区（导入歌曲、设置）、下载队列进行中任务角标、播放中动态均衡器指示。
- **性能**：将 `currentTime` 从 `PlayerContext` 拆出独立 `PlayerTimeContext`，`timeupdate`（约 4Hz）不再触发资料库/本地音乐/侧边栏整树重渲染；`NowPlaying` 仅在打开时挂载时间订阅；队列与日志轮询改为运行态自适应（1.2s / 6s）并在后台暂停；列表封面 `loading="lazy" decoding="async"`，播放栏与大封面 `priority` 优先加载；降低 sidebar/dock 的 blur 半径 30→22。
- **风格与快捷键**：Apple Music 红色进度填充、均衡器动画、vibrancy 侧边栏与账户弹窗；全局快捷键 空格播放/暂停、左右键 ±5s、⌘←/⌘→ 上下首、⌘L 歌词、⌘F 聚焦当前页搜索框。
- **macOS 深度适配**：
  - Finder 拖放音频文件/文件夹到主窗口直接导入本地曲库并刷新/播放（Rust `on_window_event` → `amdl_core::local_library::import_paths` → `amdl-dropped-files` 事件）；`bundle.fileAssociations` 关联 mp3/m4a/mp4/aac/flac/wav/ogg/opus，LaunchServices 打开文件的 argv 亦导入。
  - 新增菜单栏 Tray 模板图标（随深浅色自动反色），显示当前曲目与播放状态，左键显示/隐藏主窗口，菜单含播放/暂停、上下首、快进快退、歌词、打开下载文件夹、退出。
  - 通过 `objc2-media-player` 写入控制中心/锁屏 Now Playing 元数据与播放状态，并注册系统媒体键（`togglePlayPause`/`play`/`pause`/`previousTrack`/`nextTrack`/`seekForward`/`seekBackward`），统一派发 `amdl-menu` 动作；AppKit 调用切回主线程执行。
- **验证**：`cargo test --workspace` 全通过，`amdl-app` clippy 零告警；`npm test` 8/8、`tsc --noEmit`、前端生产构建通过；CDP 端到端验证账户卡片不再跳资料库、弹窗展开、跳转设置锚点、无横向溢出；打包 79.73 MiB，Info.plist 文件关联核对通过，覆盖安装并验证窗口/菜单栏正常启动。
