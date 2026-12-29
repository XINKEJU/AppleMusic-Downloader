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
    amdl-app/                    （待建）Tauri 2 桌面壳，加载 amdl-server 与前端产物
```

前端 `src/frontend`（Next.js 静态导出，约 2.7k 行 TSX）保持不变，由 `amdl-server` 托管静态资源，Tauri 壳仅负责窗口与系统集成。

## 3. 模块映射与进度

| Python 模块 | 行数 | Rust 对应 | 状态 |
|---|---:|---|---|
| `amdl/enums.py` + gamdl enums | ~100 | `amdl-core/src/enums.rs` | ✅ 已完成（含大小写/下划线兼容） |
| `amdl/converter.py` | 338 | `amdl-core/src/converter.rs` | ✅ 预设与参数构建已完成；子进程执行待接 |
| `amdl/options.py` | 191 | `amdl-core/src/options.rs` | ✅ 字段、默认值、别名、校验全部对齐 |
| `amdl/dependency_manager.py`（路径部分） | — | `amdl-core/src/paths.rs` | ✅ 已完成（`AMDL_DATA_DIR` / 源码树 / 用户目录） |
| `server.py` 设置读写 | — | `amdl-core/src/settings.rs` | ✅ 已完成（合并写、原子替换） |
| `task_manager.py` | 517 | `amdl-core/src/task.rs` | ✅ 队列/并发/取消/日志上限/WS 广播已完成；`NativeExecutor` 已接入 |
| `server.py` | 787 | `amdl-server/src/lib.rs` | ✅ 路由与鉴权/同源校验已移植；依赖下载进度为占位 |
| `cli.py` | 185 | `amdl-cli/src/main.rs` | ✅ `serve`/`download`/`version`/`paths` 已可用（`download` 走原生引擎） |
| `cookies.txt` 解析 | — | `amdl-core/src/cookies.rs` | ✅ 已完成（Netscape 格式、`#HttpOnly_` 前缀、浮点过期时间） |
| `core_downloader.py` | 1506 | `amdl-core/src/download.rs` + `engine.rs` + `collection.rs` + `duration.rs` + `playlist.rs` | ✅ 单曲/专辑/歌单/音乐视频链路、标签/歌词/封面、重试、时长校验、`.m3u8` 歌单、`item_progress` 实时进度；转码与依赖管理归 M4 |
| `dependency_manager.py`（下载/解压） | 663 | `amdl-core/src/deps/`（待建） | ⬜ 未开始 |
| `desktop_entry.py` + pywebview | 141 | `amdl-app`（Tauri 2） | ⬜ 未开始 |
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
- **M4 转码与依赖管理**：FFmpeg 子进程封装、子进程终止注册表、依赖检测/下载/校验（SHA-256）、`N_m3u8DL-RE` 与 `MP4Box` 可选路径。
- **M5 桌面壳与前端**：Tauri 2 窗口、文件选择对话框、系统托盘、自动更新；前端对接验证（WS 消息格式已对齐）。
- **M6 打包与发布**：GitHub Actions 交叉编译（macOS arm64/x64、Windows、Linux）、体积与启动基准对比、v3.0 发布。

## 5. 关键风险与取舍

1. **Widevine CDM（已选 GPL-3.0 路线）**：`amdl-core` 已依赖 `widevine 0.2.0`（GPL-3.0，传递依赖 `widevine-proto`），与现状 Python 版依赖 GPL 的 `pywidevine` 一致。**遗留动作（发布 v3.0 前必须决策）**：仓库 `LICENSE` 为 Unlicense、`rust/Cargo.toml` 声明 MIT、`widevine` 为 GPL-3.0，三者对分发二进制不能同时成立；已新增 `rust/THIRD_PARTY_NOTICES.md` 记录依赖与三种处理选项（整体改 GPL-3.0 / 将 `widevine` 改为默认关闭的可选 feature / 仅分发源码），待项目所有者确认后落地。若日后需回到宽松许可，替换点是 `widevine_cdm.rs`（`WidevineCdm` trait 已隔离，其余模块不受影响）。
2. **实测踩坑（已修）**：`webplayback` 端点对 User-Agent 敏感——缺省 UA 返回 `failureType: 5002`，需带 `python-httpx/0.29.0`（或浏览器 UA）；短 PSSH（`data:;base64,...` 仅 16 字节 key id）需按 `WidevinePsshData` 手工编码（字段 1 varint=1，字段 2 bytes=key id）。
3. **yt-dlp 不可整体重写**：原项目用 yt-dlp 做 HLS 分段下载，Rust 侧用 `reqwest` + 自写 HLS 下载器替代；不追求兼容 yt-dlp 的 extractor 生态。
4. **Wrapper v2 服务**：外部依赖（`127.0.0.1:10020`，API 版本 `0.0.2`），Rust 只做 HTTP 客户端，协议简单、风险低。
5. **ammuxer 去 pyo3（已完成）**：`amdl-mux` 与 gamdl 的 `ammuxer` 保持同一算法实现，仅去掉 PyO3 绑定层；后续若上游 ammuxer 更新，可用同样方式重新同步。
6. **前端契约**：WS 消息类型（`status`/`progress`/`item_progress`/`parsing`/`subscribed`/`pong`）与 REST 载荷已在 M0 对齐并有测试覆盖。

## 6. 验收标准

- 同一份 `settings.json` 与 cookies 文件可直接被 Rust 版读取使用。
- 前端无需改动即可完成：提交任务、查看进度、取消任务、清理临时目录、保存设置。
- macOS arm64 DMG ≤ 15 MB，冷启动 ≤ 0.5 s，内存常驻 ≤ 50 MB。
- 与 Python 版并行跑同一歌单，输出文件数量、命名、标签、封面、歌词一致。

## 7. 当前可运行命令

```bash
cd rust
cargo test --workspace                      # 116 项单元测试（core 97 + mux 15 + server 4）
AMDL_TEST_COOKIES=/path/to/cookies.txt cargo test -p amdl-core -- --ignored   # 9 项真网测试（其中 2 项另需 AMDL_TEST_WVD）
cargo run -p amdl-cli -- version            # amdl 2.5.2
cargo run -p amdl-cli -- paths              # 查看数据目录解析
cargo run -p amdl-cli -- serve --port 8000  # 启动 HTTP/WS 服务（NativeExecutor）
cargo run -p amdl-cli -- download "<歌曲/专辑/歌单/音乐视频 URL>" --cookies <cookies.txt> --output ./out
```

### 已知未闭环项

- 真实 `.wvd` 端到端解密：本机无设备文件，`live_song_download_end_to_end_with_tags` 与 `live_widevine_license_exchange` 已就绪待有设备时执行。
- FairPlay Wrapper 路径（`WrapperApi` + `decrypt_and_mux_wrapper`）未真网联调（MV 已接入该分支）。
- 艺人页（`/artist/`）与 `post`（上传视频）URL 尚未支持，会返回明确错误。
- `audio_format` / `video_format` 转码、依赖下载管理与子进程终止归 M4；Tauri 壳与打包归 M5/M6。
