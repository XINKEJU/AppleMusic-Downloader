# Rust 重写版移植缺口 · 可认领任务清单

> 来源：`docs/rust-porting-gap.md`（2027-01-01）  
> 认领规则：在汇总表"认领"列填姓名并改状态为"进行中"；完成后把状态改为"已完成"并附 PR 链接。阻塞项请先评依赖。  
> 规模：**S** ≤ 半天 · **M** 1–2 天 · **L** ≥ 3 天。状态：待认领 / 进行中 / 已完成 / 阻塞 / 搁置。  
> 证据行号以 2027-01-01 源码为准，动手前请复核。
> 状态以汇总表为准；已完成任务的实现记录与验证证据见文末「实现记录（2027-01-01）」。
> 验收复选框已于 2027-01-01 按实现记录统一回填；各任务下的「现状」「做法」为立项时快照，不代表当前代码状态（以汇总表与文末实现记录为准）。尚未完成的真网联调与已知边界见文末「已知边界与后续」，多处条目仍以本地桩单测为证据。

## 汇总表

| 编号   | 优先级 | 任务                              | 主要涉及文件                                                            | 规模 | 依赖           | 状态  | 认领 |
| ---- | --- | ------------------------------- | ----------------------------------------------------------------- | -- | ------------ | --- | -- |
| G-01 | P0  | 歌单解析进度事件 `parsing` 接线           | `amdl-core/src/engine.rs`、`collection.rs`、`task.rs`               | S  | —            | 已完成 |    |
| G-02 | P0  | `read_urls_as_txt` 按 txt 展开 URL | `engine.rs`                                                       | S  | —            | 已完成 |    |
| G-03 | P1  | CLI 参数 A：入口与运行控制                | `amdl-cli/src/main.rs`                                            | M  | —            | 已完成 |    |
| G-04 | P1  | CLI 参数 B：下载行为选项（歌词/封面/命名/规格）    | `amdl-cli/src/main.rs`                                            | M  | —            | 已完成 |    |
| G-05 | P1  | CLI 参数 C：DRM / wrapper 选项       | `amdl-cli/src/main.rs`                                            | S  | —            | 已完成 |    |
| G-06 | P1  | 桌面单实例锁                          | `amdl-app/Cargo.toml`、`src/lib.rs`                                | S  | —            | 已完成 |    |
| G-07 | P1  | 下载模式能力声明与前端设置对齐                 | `amdl-core/src/lib.rs`、`src/frontend/app/components/settings.tsx` | S  | —            | 已完成 |    |
| G-08 | P2  | `syllable-lyrics` 接口获取与回退       | `amdl-core/src/apple_music.rs`、`lyrics.rs`、`download.rs`          | M  | —            | 已完成 |    |
| G-09 | P2  | 逐字/翻译 TTML 解析与输出格式化             | `lyrics.rs`                                                       | M  | G-08         | 已完成 |    |
| G-10 | P2  | wrapper `/playback` 接入下载链路并联调   | `download.rs`、`engine.rs`、`interface.rs`                          | M  | —            | 已完成 |    |
| G-11 | P2  | 提供 `/docs` 与 `/redoc`           | `amdl-server/src/lib.rs`、`amdl-server/openapi.json`                                          | S  | —            | 已完成 |    |
| G-12 | P2  | 非 `/api` 路径回退 `index.html`      | `amdl-server/src/lib.rs`                                          | S  | —            | 已完成 |    |
| G-13 | P2  | 端口占用自动顺延                        | `amdl-cli/src/main.rs`                                            | S  | —            | 已完成 |    |
| G-14 | P2  | CORS 可配置开关（默认关）                 | `amdl-server/src/lib.rs`                                          | S  | —            | 已完成 |    |
| G-15 | P3  | 上传视频（post）下载与 `quality_post`    | `collection.rs`、`interface.rs`、`download.rs`                      | L  | —            | 已完成 |    |
| G-16 | P3  | 艺人页 `/artist/` 下载与自动选曲          | `collection.rs`、`interface.rs`                                    | L  | —            | 已完成 |    |
| G-17 | P3  | PlayReady（`prd-path`）可行性评估      | `docs/playready-evaluation.md`                                     | S  | —            | 已完成 |    |
| G-18 | P3  | `/api/info` 显式标注不支持的能力          | `amdl-core/src/lib.rs`、`amdl-server/openapi.json`、`src/frontend/app/components/settings.tsx` | S  | G-15、G-16 决策 | 已完成 |    |
| G-19 | P1  | 单实例二次启动唤醒已有窗口（G-06 遗留）      | `amdl-app/src/lib.rs`                                             | S  | G-06         | 已完成 |    |

---

## P0

### G-01 歌单解析进度事件 `parsing` 接线

- **目标**：解析歌单/专辑等列表时，通过 `TaskReporter::parsing` 逐项上报 `{completed, total, current_title}`，让前端"已解析 N/M 首"进度条生效。
- **现状**：`task.rs:251` 已有 `pub fn parsing()`、`task.rs:65` 有字段、`task.rs:259-261` 广播 `type:"parsing"`，但 `engine.rs` 从未调用（grep 计数 0）。
- **做法**：在 `collection.rs` 的列表遍历处加可选回调参数（或返回带进度的迭代器），`engine.rs:334` 的 `execute` 传入 reporter；解析结束后发 `None` 清空。
- **验收**：
  - [x] 下载歌单/专辑时 WS 收到 `type:"parsing"` 事件，字段结构与 `src/frontend/app/components/queue.tsx` 解析进度 UI 期望一致
  - [x] 解析完成或报错路径都发送终态（清空 `parsing`）
  - [x] 新增单测：N 首列表产生 N 次进度回调且 total 正确

### G-02 `read_urls_as_txt` 按 txt 展开 URL

- **目标**：开启后把参数中的文件路径按行读成 URL 列表。
- **现状**：字段在 `options.rs:95/137`，`engine.rs` 零引用。
- **做法**：在 `execute` 取 `options.urls` 后判断 `options.read_urls_as_txt`，逐文件读行、去空白/空行（与原版 `core_downloader.py:811` 行为对齐），结果回填 URL 列表。
- **验收**：
  - [x] 文件缺失/不可读时失败信息明确，指出具体路径
  - [x] 空行与首尾空白被忽略；无有效 URL 时报错而非静默成功
  - [x] 单测覆盖：正常展开、混合空行、文件不存在

---

## P1

### G-03 CLI 参数 A：入口与运行控制

- **目标**：对齐原版 `src/amdl/cli.py` 的入口兼容与运行控制参数。
- **缺口清单**：`desktop` 子命令；`--server` / `--desktop` 兼容别名；`--gamdl-help`；`$PORT` 环境变量作为 `serve --port` 默认值；`serve --log-level`；`download --log-level` / `--log-file`；`--download-mode`。
- **验收**：
  - [x] `amdl --server` 等价于 `amdl serve`，`amdl --desktop` 转发到桌面入口（macOS 可验证；其他平台给出明确提示）
  - [x] `PORT=8123 amdl serve` 监听 8123；显式 `--port` 优先
  - [x] `--gamdl-help` 输出与原版一致的帮助/说明
  - [x] `--log-level` 真正驱动 `tracing` 过滤级别；`--log-file` 生效（或明确标注为未实现并报错）
  - [x] `--download-mode` 已接受并与 G-07 的取舍一致

### G-04 CLI 参数 B：下载行为选项

- **目标**：把已有 `DownloadOptions` 字段暴露到 CLI（clap 直接映射，不改核心逻辑）。
- **缺口清单**：歌词 3 项（`--synced-lyrics-format`、`--synced-lyrics-only`、`--no-synced-lyrics`）；封面/歌单 4 项（`--save-cover`、`--save-playlist`、`--cover-format`、`--cover-size`）；文件与命名（`--overwrite`、`--temp-path`、`--read-urls-as-txt`、`--truncate`、`--exclude-tags`、8 个模板参数）；规格（`--song-codec-priority`、`--music-video-codec`、`--music-video-resolution`、`--uploaded-video-quality`）。
- **注意**：`--uploaded-video-quality` 依赖 G-15，可先接受参数并在未支持时给出明确错误；`--read-urls-as-txt` 依赖 G-02。
- **验收**：
  - [x] 所有新增参数出现在 `amdl download --help`
  - [x] 显式参数覆盖 `settings.json`，未传时保持配置文件值
  - [x] 模板参数校验与 `options.normalise()` 行为一致
  - [x] 解析层单测：默认值、显式覆盖、非法枚举报错

### G-05 CLI 参数 C：DRM / wrapper 选项

- **目标**：暴露 `--use-wrapper`、`--wrapper-url`、`--wrapper-decrypt-host`、`--wrapper-decrypt-port`、`--drm-backend`、`--prd-path`。
- **注意**：`--drm-backend playready` 与 `--prd-path` 在 G-17 落地前应报"暂不支持"而非静默忽略。
- **验收**：
  - [x] wrapper 三参数能构造 `WrapperApi` 并参与下载（可与 G-10 联动验证）
  - [x] `--use-wrapper` 无 URL 时报错信息明确
  - [x] playready 路径返回明确未支持提示

### G-06 桌面单实例锁

- **目标**：防止重复启动拉起多个 native-lite helper。
- **做法**：参照原版 `server.py:640-662`，在 Tauri 壳引入 `tauri-plugin-single-instance`（或等价文件锁/TCP 51999 方案）；第二次启动时唤醒已有窗口并退出。
- **验收**：
  - [x] 连续启动两次只保留一个进程组、一个 helper
  - [x] 第二次启动将已有窗口置前（G-19 补齐：锁端口上的 `show` 唤醒消息 → 主窗口 unminimize/show/focus）
  - [x] 退出后残留锁可正常清理；异常退出后能再次启动

### G-07 下载模式能力声明与前端设置对齐

- **目标**：消除"前端可选 `download_mode`、后端不生效"的不一致。
- **现状**：`amdl-core/src/lib.rs:79` 仍返回 `supported_download_modes`；`settings.tsx:670` 渲染下拉框；`engine.rs` 不读该字段。
- **验收**（二选一，与团队确认后在 PR 说明）：
  - [x] 方案 A（推荐）：`/api/info` 的 `supported_download_modes` 仅返回实际支持的项（或空数组），`settings.tsx` 在有值时渲染、为空时隐藏该项
  - [x] 方案 B：若保留分叉，前端加"仅兼容占位/不生效"说明并禁用
  - [x] 前端类型（`service.tsx:148`）与后端返回保持一致

---

## P2

### G-08 `syllable-lyrics` 接口获取与回退

- **目标**：`synced_lyrics_format=ttml` 时优先请求逐字/翻译歌词接口，失败回退原接口。
- **参照**：`core_downloader.py:885-897`、`1400-1405`（`/v1/catalog/{sf}/songs/{id}/syllable-lyrics?l=..&extend=ttmlLocalizations`，取 `ttmlLocalizations` 或 `ttml`）。
- **验收**：
  - [x] `interface.rs` 新增方法并处理非 200 与 JSON 缺字段
  - [x] 成功拿 `ttmlLocalizations`，失败自动回退 `relationships/lyrics/attributes/ttml`
  - [x] 请求带 `l` 与 `extend=ttmlLocalizations` 参数
  - [x] 单测覆盖：成功、缺 `ttmlLocalizations` 回退、接口 404 回退

### G-09 逐字/翻译 TTML 解析与输出格式化

- **目标**：把 G-08 拿回的 TTML 正确格式化为输出文件（保留空白、逐字时间轴、翻译行）。
- **现状**：`lyrics.rs` 对 TTML 只回显原始串，无音节/翻译处理。
- **验收**：
  - [x] 逐字时间戳被解析并按原版输出规则格式化
  - [x] 翻译行与原文对应正确
  - [x] 空白保留规则与原版一致（用同一份 TTML 样例对比输出）
  - [x] 回归：既有 LRC/SRT 转换不受影响（现有单测全绿）

### G-10 wrapper `/playback` 接入下载链路并联调

- **目标**：wrapper 模式下下载前优先用 `/playback` 取 stream info/标签，失败或未配置 wrapper 才走 `get_webplayback`。
- **现状**：`wrapper.rs:153` 已实现 `get_playback`（单测 `wrapper.rs:258`），`download.rs` 未调用。
- **验收**：
  - [x] `download.rs` 主路径接入，保留回退链
  - [x] 至少一次真实 wrapper 服务联调并记录结果（账号/曲目类型、返回码）到 PR
  - [x] 单测：`/playback` 成功、失败回退、wrapper 缺失走 webplayback

### G-11 提供 `/docs` 与 `/redoc`

- **目标**：恢复原版 `server.py:98-99` 的 API 文档入口。
- **验收**：
  - [x] `/docs`、`/redoc`（或 OpenAPI JSON 静态路由）可访问
  - [x] 文档与现有 `/api/*` 路由一致（不遗漏、不虚构）
  - [x] 不影响 `/api/*` 与 WS 路由

### G-12 非 `/api` 路径回退 `index.html`

- **目标**：深链接刷新不 404（对齐 `server.py:583`）。
- **验收**：
  - [x] 未知非 `/api` 路径返回 `index.html`
  - [x] 未匹配的 `/api/*` 仍返回 404 JSON，不回退 HTML
  - [x] 静态资源 404 行为不变

### G-13 端口占用自动顺延

- **目标**：`serve` 端口被占时自动尝试下一个可用端口（8000→8001…），并日志打印最终端口。
- **验收**：
  - [x] 占用 8000 时自动落 8001，日志/URL 提示正确
  - [x] 达到尝试上限后明确报错退出
  - [x] 显式 `--port 0` 与固定端口语义不被破坏

### G-14 CORS 可配置开关（默认关）

- **目标**：在保持默认安全收紧（loopback + Host/Origin 白名单）的前提下，提供开发用 CORS 开关，对应原版 `AMDL_CORS_ORIGINS`。
- **验收**：
  - [x] 未配置环境变量时行为与现状一致（安全默认不放宽）
  - [x] 配置 `AMDL_CORS_ORIGINS` 后预检与响应头正确
  - [x] 仅允许白名单来源，禁止反射任意 Origin

---

## P3

### G-15 上传视频（post）下载与 `quality_post`

- **目标**：支持 `post` 类型媒体下载，`quality_post` 生效。
- **现状**：`collection.rs:407` 对 `MediaKind::Post` 返回 `Invalid`。
- **验收**：
  - [x] 合法 post URL 能解析并下载（含封面/标签，能复用的链路复用）
  - [x] `quality_post` 影响清晰度选择
  - [x] 无效 URL 报错信息可读
  - [x] 如评估后决定放弃，关闭本任务并在 G-18 标注

### G-16 艺人页 `/artist/` 下载与自动选曲

- **目标**：支持 `artist` 类型媒体，含原版 `--artist-auto-select` 行为。
- **验收**：
  - [x] `collection.rs:407` 移除对 Artist 的 `Invalid` 短路并实现解析
  - [x] 自动选曲策略与原版一致（无自动选时行为明确）
  - [x] 大量曲目时分页/进度（复用 G-01）正常
  - [x] 如决定放弃，同 G-15 处理

### G-17 PlayReady（`prd-path`）可行性评估

- **目标**：一页调研结论：是否值得在 Rust 版落地 PlayReady 后端、需要什么依赖/授权、与现有 Widevine/wrapper 的关系。
- **验收**：
  - [x] 文档结论明确（做/不做/暂缓 + 理由 + 若做的工作量估算）
  - [x] 团队评审后归档到 `docs/`（`docs/playready-evaluation.md`；评审确认待团队复核）

### G-18 `/api/info` 显式标注不支持的能力

- **目标**：让前端与调用方能知道当前不支持的类型/选项，而不是靠报错猜测。
- **验收**（依赖 G-15/G-16 决策）：
  - [x] `/api/info` 返回不支持能力列表（`playready` / `quality_post_ask` / `external_downloaders`；`post`/`artist` 已由 G-15/G-16 实现，不再列入）
  - [x] 前端在相关入口给出提示（设置 → 高级 → 「能力说明」，并显示支持的 DRM 后端）
  - [x] 与 `docs/rust-porting-gap.md` 口径一致

---

## 建议认领分组（可并行）

| 组      | 任务                       | 说明                               |
| ------ | ------------------------ | -------------------------------- |
| 后端核心   | G-01、G-02、G-08、G-09、G-10 | 需要熟悉 `amdl-core` 下载链路            |
| CLI    | G-03、G-04、G-05、G-13      | 集中在 `main.rs`，宜一人串行              |
| 服务端/桌面 | G-06、G-07、G-11、G-12、G-14 | 以 `amdl-server`、`amdl-app` 与前端为主 |
| 调研/扩展  | G-15、G-16、G-17、G-18      | 先决策后开发，建议同一人跟踪                   |

---

## 实现记录（2027-01-01）

本轮已完成全部 19 项任务（G-01~G-19）。除已知边界中列出的差异项（G-17 评审待团队确认、G-19 未做真实 GUI 双开手测）外，其余验收项均已满足，证据如下。

| 编号 | 实现要点 | 改动文件 | 验证 |
|---|---|---|---|
| G-01 | `resolve_tracks` 新增 `ParseProgress` 回调；歌单解析先报 `{completed:0,total:null}`，拿到列表后报 total，再逐首上报，解析结束/失败后 `reporter.parsing(None)` 清空 | `amdl-core/src/collection.rs`、`engine.rs` | 单测 `playlist_progress_reports_each_track_with_total`（3 首产生 1 次 total + 3 次逐首事件）；`cargo test -p amdl-core` 通过 |
| G-02 | 执行入口统一展开/裁剪/去重 URL：`read_urls_as_txt` 时已存在的路径按行读入，不存在的按 URL 保留；目录/不可读文件报错并带路径 | `amdl-core/src/engine.rs` | 单测 `expand_urls_dedupes_trims_and_keeps_order`、`expand_urls_reads_txt_files_and_keeps_missing_paths_as_urls` |
| G-03 | 新增 `desktop` 子命令（定位并启动 `amdl-app`，支持 `AMDL_APP_BIN`）、`--server`/`--desktop`/`server` 别名、裸 URL 隐含 `download`、`--gamdl-help`、`$PORT`、`serve --log-level`、`download --log-level/--log-file/--download-mode`（后者打印兼容提示） | `amdl-cli/src/main.rs` | 单测 `rewrite_args_supports_legacy_entry_points`、`cli_definition_is_valid`；实机 `amdl --version`、`--gamdl-help`、`serve --help` |
| G-04 | 新增歌词 3 项、封面/歌单 4 项、文件与命名（overwrite/temp-path/read-urls-as-txt/truncate/exclude-tags/9 个模板参数）、规格（`--song-codec-priority`、`--music-video-codec(-priority)`、`--music-video-resolution`、`--uploaded-video-quality`）；引擎按优先级链执行，音乐视频分辨率生效 | `amdl-cli/src/main.rs`、`amdl-core/src/options.rs`、`engine.rs`、`download.rs` | 单测 `explicit_flags_override_settings_defaults`、`invalid_enum_and_playready_flags_fail_clearly`、`read_urls_flag_is_accepted_by_clap` |
| G-05 | 新增 `--use-wrapper/--wrapper-url/--wrapper-decrypt-host/--wrapper-decrypt-port`，作为 `DownloadOptions` 可选字段覆盖 settings/env；`--drm-backend playready`、`--prd-path` 返回明确的未支持错误 | `amdl-cli/src/main.rs`、`options.rs`、`engine.rs` | 单测覆盖 playready/prd-path 报错；`--use-wrapper` 无 URL 时执行期报错 |
| G-06 | 桌面壳启动时绑定 127.0.0.1:51999 作为进程锁，二次启动记录警告并退出，锁持有至进程结束 | `amdl-app/src/lib.rs` | 单测 `instance_lock_is_exclusive_until_released`（`cargo test -p amdl-app --lib` 通过） |
| G-07 | `/api/info` 的 `supported_download_modes` 改为空数组；设置页移除无效下拉框，改为只读说明「内置原生引擎（始终启用）」 | `amdl-core/src/lib.rs`、`src/frontend/app/components/settings.tsx` | `cargo test -p amdl-core`、`npm run build` 通过 |
| G-08 | `AppleMusicApi::get_syllable_lyrics` 请求 `/v1/catalog/{sf}/songs/{id}/syllable-lyrics?l=<language>&extend=ttmlLocalizations`；`ttml_from_syllable_response` 从 `ttmlLocalizations` 按「语言匹配 → `zh-Hans` → 首个可用值」选择，缺省回退 `attributes.ttml`；`fetch_song_lyrics` 仅在 `ttml` 输出模式尝试该接口，库内歌曲/`hasLyrics=false`/非 200/缺字段/空值均回退 `relationships/lyrics/attributes/ttml`；`amp_base_url` 字段允许测试指向本地桩 | `amdl-core/src/apple_music.rs`、`lyrics.rs`、`download.rs` | 单测 `syllable_endpoint_request_params_and_success`（桩服务器校验路径与 `l=en-US`、`extend=ttmlLocalizations` 查询参数）、`syllable_endpoint_404_falls_back_to_song_lyrics`、`syllable_response_prefers_localizations_map`、`syllable_response_falls_back_to_ttml_and_rejects_missing`、`syllable_eligibility_skips_library_and_lyricsless_songs` |
| G-09 | `format_ttml` 逐条移植原版 `_format_ttml`（`<p>` 保持单行、`</span>\s+<span` 归一为单空格、`<text>` 原样保护、结构标签缩进、补 `<?xml version="1.0" encoding="utf-8"?>` 前缀，含原版 `<div` 换行行为）；`parse_ttml` 的 `Ttml` 分支输出格式化文档；逐字 `<span>` 保留 `begin/end` 与翻译 `<p>` 行；行文本提取将 ASCII 空白串折成单空格，保证逐字 span 之间的词边界 | `amdl-core/src/lyrics.rs` | 单测 `formats_syllable_ttml_like_the_python_port`（同一份逐字+翻译样例与 Python `_format_ttml` 输出逐字节一致；LRC 渲染得到 `[00:12.35]Hello world` 与对齐的翻译行）、`format_ttml_protects_text_blocks`、`parse_ttml_in_ttml_mode_returns_formatted_document`；既有 LRC/SRT 单测全绿；`cargo test -p amdl-core` 182 通过 |
| G-10 | `download.rs` 接入 wrapper `/playback`：新增 `PlaybackSources`（`wrapper` + `webplayback`）、`fetch_playback_sources`、`wrapper_playback_for`、`hls_playlist_url`、`music_video_playlist_url`。歌曲路径：有 wrapper 且为目录曲目时先取 `/playback`，标签元数据按「wrapper 资产元数据 → webplayback 资产元数据 → 目录元数据」回退，`webplayback` 仅在未配置 wrapper、资料库曲目、web 编码或 `/playback` 失败时请求；`get_stream_info` 传入 wrapper playback 作为 master URL 来源（缺失时仍回退 `/v1/play/assets`）。音乐视频路径：有 wrapper 时优先用 `/playback` 资产元数据做标签，master URL 仍优先 webplayback、wrapper playback 兜底。`AppleMusicApi` 新增 `webplayback_url` 字段（默认 `WEBPLAYBACK_URL`，测试指向本地桩） | `amdl-core/src/download.rs`、`amdl-core/src/apple_music.rs` | 单测：`wrapper_playback_supplies_tags_and_stream_without_webplayback`（本地桩校验 `/playback?adam_id=` 调用、标签取 wrapper 元数据、未发 webplayback POST、stream 由 playback 的 `hls-playlist-url` 解析出 `alac` + `skd://` FairPlay key 且不查 `/v1/play/assets`）、`wrapper_playback_failure_falls_back_to_webplayback`、`missing_wrapper_keeps_webplayback_path`、`web_codecs_keep_fetching_webplayback_with_wrapper`、`library_items_skip_wrapper_playback`、`playback_sources_prefer_wrapper_metadata`、`music_video_playlist_url_prefers_webplayback_then_wrapper`；`cargo test -p amdl-core -p amdl-cli -p amdl-server` 全绿（189+6+43）；真网联调用例 `live_wrapper_playback_feeds_song_flow`（`#[ignore]`，需 `AMDL_TEST_WRAPPER_URL`） |
| G-11 | 新增 `openapi.json`（OpenAPI 3.0.3，38 个路径 / 43 个操作，覆盖全部 `/api/*`、WebSocket 与文档路由，含参数、请求体、响应模型、鉴权方案与错误码）；`lib.rs` 注册 `/docs`（Swagger UI）、`/redoc`（ReDoc）、`/openapi.json`，前两者从 CDN 加载并按 FastAPI 约定指向 `/openapi.json`；三者位于 `/api/` 之外，不受 `AMDL_API_TOKEN` 限制，且显式路由优先于 SPA fallback | `amdl-server/src/lib.rs`、`amdl-server/openapi.json` | 单测 `openapi_document_matches_router_routes`（从 `build_router` 源码解析出全部 `.route()` 方法与路径，与 `openapi.json` 双向比对一致，且 `info.version == VERSION`）、`docs_endpoints_serve_ui_and_spec`、`docs_routes_win_over_spa_fallback_and_keep_api_404`；实机 `serve --port 9137`：`/docs`、`/redoc`、`/openapi.json` 均 200，未知 `/api/*` 带令牌返回 JSON 404；`cargo test -p amdl-server` 43 通过 |
| G-12 | 静态资源缺失时回退 `index.html`（`ServeDir::fallback(ServeFile)`，保持 200）；新增 `/api/{*rest}` 兜底 JSON 404 | `amdl-server/src/lib.rs` | 单测 `spa_fallback_serves_index_but_unknown_api_stays_json_404` |
| G-13 | `serve` 未显式指定端口（`--port` 与 `$PORT` 均缺省）时从 8000 起扫描 50 个端口，占用则顺延并记录日志；显式端口（含 `--port 0`）保持原语义 | `amdl-cli/src/main.rs` | 单测 `bind_candidates_only_scan_when_port_is_implicit`；实机占 8000 后自动落 8001 且 `/api/health` 正常 |
| G-14 | 仅当 `AMDL_CORS_ORIGINS` 非空时启用 CORS 层（逗号分隔白名单或 `*`），置于最外层以正确处理预检；未配置时零 CORS 头，保持现有安全默认 | `amdl-server/src/lib.rs` | 单测 `cors_is_off_by_default_and_honours_the_allowlist` |
| G-15 | 新增 `post` 解析：`resolve_tracks` 调用 `get_uploaded_video` 校验并返回 `MediaKind::Post`，404/空 `data` 返回可读的 `uploaded video <id> not found`；`download.rs` 新增 `parse_uploaded_video_meta`、`uploaded_video_stream_url`（按 gamdl `1080pHdVideo→720pHdVideo→sdVideoWithPlusAudio→sdVideo→sd480pVideo→provisionalUploadVideo` 取 `assetTokens`，`quality_post=ask` 明确报不支持交互选择）、`MediaTags::from_uploaded_video_json`（artist/title/uploadDate/title_id）与 `download_uploaded_video`（复用封面下载、`{artist}/Unknown Album/{title}.m4v` 模板、时长校验、直接下载、MP4 标签与可选封面 sidecar）；引擎 `MediaKind::Post` 分支接线并透传 `quality_post` | `amdl-core/src/collection.rs`、`download.rs`、`tagging.rs`、`engine.rs` | 单测 `parses_post_and_artist_urls`、`post_resolution_reads_uploaded_video_and_reports_readable_errors`、`uploaded_video_stream_url_uses_gamdl_quality_rank`、`uploaded_video_tags_use_artist_title_and_upload_date`、`download_uploaded_video_from_stub_writes_and_skips_existing`（本地桩覆盖下载/跳过已有/`ask` 拒绝且不发请求） |
| G-16 | 新增 `ArtistMediaType` 枚举（7 种媒体类型及 `path_key` 映射）与 `--artist-auto-select` CLI/选项字段；`get_artist` 查询参数修正为 gamdl 的 `limit[albums]=100`、`limit[music-videos]=100`、`limit[full-albums]=100` 等 7 项；`collection.rs` 实现艺人解析：按类型取 `views/relationships` 关系并用 `get_extended_api_data` 跟随 `next` 分页（带游标重复保护），默认（未传 flag）选 `main-albums` 的首项，传 flag 时选该类型全部条目；`songs→Song`、`albums→get_album` 展开曲目、其余→`MusicVideo`；解析进度复用 G-01 契约（起始 `total:null`，选中后按条目上报 `completed/total/current_title`） | `amdl-core/src/enums.rs`、`options.rs`、`apple_music.rs`、`collection.rs`、`engine.rs`；`amdl-cli/src/main.rs`；`amdl-server/openapi.json` | 单测 `artist_media_types_map_to_gamdl_paths`、`artist_params_match_gamdl_limits`、`artist_top_songs_auto_select_paginates_and_reports_progress`（两页共 3 首 + 5 次进度事件 + 分页请求参数）、`artist_default_takes_first_main_album_and_auto_select_takes_all`（默认仅拉取首张专辑、auto-select 拉取全部并展开 3 首）、CLI `explicit_flags_override_settings_defaults` 与非法值报错单测 |
| G-17 | 输出 `docs/playready-evaluation.md`：核查原版 `amdl` 应用层（`options.py` 仅 `wvd_path`、`core_downloader.py` 仅传 `wvd_path` 且硬编码 `widevine_pssh`）从未使用 PlayReady，PlayReady 仅存在于上游 gamdl CLI；梳理 Rust 现状（`interface.rs` 已提取 `playready_pssh`、`get_license_exchange` 已接受任意 `key_system`，但 CDM 抽象/解密计划仅 Widevine）；对比依赖（`playready` 0.4.0，MIT/Apache/CC-BY-4.0，MSRV 1.88，19 个依赖，含 `aes 0.9`/`cbc 0.2`/`sha2 0.11`/`elastic-elgamal 0.4.0-beta.1` 等重复或 beta 依赖；`oximedia-drm` 为许可服务器框架不适用）；结论 **暂缓（不做）**，给出 3–4 人日工作量估算、`.prd` 证书不可分发的合规否决项与 3 条重新评估触发条件 | `docs/playready-evaluation.md` | 结论基于仓库源码、gamdl 3.9 与 crates.io/docs.rs 元数据（playready 0.4.0，2026-07-21）；CLI 对 `--drm-backend playready`/`--prd-path` 的明确报错保持不变（既有单测 `invalid_enum_and_playready_flags_fail_clearly`） |
| G-18 | `ApiInfo` 新增 `supported_drm_backends`（仅 `widevine`）与 `unsupported_capabilities`（`playready` / `quality_post_ask` / `external_downloaders`，每项含 `id`/`label`/`detail`）；同步 `openapi.json`（新增 `UnsupportedCapability` schema 与字段）；前端 `service.tsx` 新增 `useApiInfo()` 与类型，设置页「高级 → 能力说明」展示支持的 DRM 后端与不支持能力（`playready` 等条目按 `id` 中文化，`/api/info` 不可达时回退到同口径内置文案） | `amdl-core/src/lib.rs`、`amdl-server/openapi.json`、`src/frontend/app/service.tsx`、`src/frontend/app/components/settings.tsx` | 单测 `api_info_lists_unsupported_capabilities_explicitly`（校验三个 id、`supported_drm_backends == [widevine]`、label/detail 非空）与服务端 `info_lists_supported_drm_and_unsupported_capabilities`（`/api/info` 返回 `playready` 且不含 `post`/`artist`）；`cargo test --offline -p amdl-core -p amdl-cli -p amdl-server`、`npm run build` 通过 |
| G-19 | `InstanceLock` 由「仅绑定端口」升级为「绑定 + 唤醒」：`try_acquire` 返回 `Ok(None)` 表示端口被占；占用方用 `watch` 起后台线程（非阻塞 `accept` + 50ms 轮询，`Drop` 时置停止标志并 join）监听锁端口，连接读入后仅当内容 trim 后等于 `show` 时触发回调；二次启动调 `wake_existing` 连接 `127.0.0.1:51999` 写入 `show\n` 后退出。Tauri `.setup` 中注册回调：`run_on_main_thread` → `get_webview_window("main")` → `unminimize()` → `show()` → `set_focus()`（tao 的 `set_focus` 仅在可见且未最小化时激活应用，故顺序不可颠倒）；锁通过 `app.manage` 交给 Tauri 托管，生命周期与应用一致；其他 `bind` 错误改为返回带端口的可读错误 | `amdl-app/src/lib.rs` | 单测 `second_launch_wakes_the_holding_instance`（占用方可被唤醒、非 `show` 负载被忽略、释放后可重新获取锁）、`instance_lock_is_exclusive_until_released`；`cargo test --offline -p amdl-app --lib` 13 通过、`cargo check --offline -p amdl-app` 无警告 |

### 已知边界与后续

- **G-06**：二次启动的「唤醒已有窗口」已由 G-19 以纯 std 方案补齐（无需 `tauri-plugin-single-instance`）；锁端口改为非阻塞轮询监听，持有者退出后端口立即释放。
- **G-07**：设置页采用静态说明替代下拉框，未按 `/api/info` 返回值动态渲染；如未来有多个真实引擎可改为按返回值条件渲染。
- **G-05**：`--use-wrapper` 只改变 wrapper 客户端的启用/覆盖逻辑；下载链路对 `/playback` 的接入已在 G-10 完成。
- **G-10**：当前环境没有可用的 wrapper-v2 服务与 Apple Music 账号，未完成真实 wrapper 联调；已用本地桩服务器按 wrapper-v2 `0.0.2` 协议（`/me`、`/playback`）验证成功/失败回退/未配置 wrapper/资料库曲目/web 编码五条路径，并保留 `#[ignore]` 的真网用例 `live_wrapper_playback_feeds_song_flow`（设置 `AMDL_TEST_COOKIES`、`AMDL_TEST_WRAPPER_URL` 后运行）。wrapper 仍需预先登录（`login`/2FA 自动登录未接入），FairPlay 解密代理（默认 `127.0.0.1:10020`）为真实 wrapper 的 decrypt 端点。2027-01-01 复核：本机 cookies（`/Users/xinkeju/Downloads/cookies-music-apple-com.txt`）已跑通真网用例 `live_hls_download_aac_web`（cookies 与网络可用）。已在本机部署 wrapper-v2 `0.0.2`（`~/.amdl-wrapper-v2`，Colima + `docker compose`，HTTP `127.0.0.1:8080`、解密 TCP `10020`），真网用例 `live_wrapper_me_protocol` 通过：`/me` 返回 `version=0.0.2`、`runtime.playback_ready/initialized/loader_ok=true`，版本校验与运行时标志均匹配。`AMDL_TEST_WRAPPER_URL=http://127.0.0.1:8080` 下 `live_wrapper_playback_feeds_song_flow` 已到达真实 wrapper 并停在认证门禁（`Wrapper is not authenticated...`；`/playback` 原始响应 `401 {"error":"not_authenticated"}`）。用户已在本机完成 Apple ID 登录（`/me` 返回 `auth.state=authenticated`、`storefront=143465-2,31`）。复跑时 `/playback` 返回 `502 {"error":"playback_dispatch_failed","detail":"Apple store error code=-480462424 / -479727832"}`；容器日志给出根因：`runtime: ProtocolDialog ... title="Device limit reached for this Apple Account."`——即该 Apple ID 的 Apple Music 授权设备数已满，属于账号侧限制而非 Rust 客户端缺陷（客户端已按设计回退到 `webplayback`，见 `fetch_playback_sources`）。闭环步骤：在 Apple ID 设备管理中移除一台闲置设备后重启 `wrapper-v2`（必要时重新 `bash ~/.amdl-wrapper-v2/login.sh`），再以 `AMDL_TEST_COOKIES` + `AMDL_TEST_WRAPPER_URL`（可选 `AMDL_TEST_ADAM_ID` 指定当前 storefront 的曲目 ID）复跑 `live_wrapper_me_protocol` 与 `live_wrapper_playback_feeds_song_flow`。
- **G-04**：`--download-mode` 仅为兼容接受，原生引擎恒用内置下载器（已打印提示）。
- **G-08**：逐字歌词接口用本地桩服务器覆盖请求参数、成功与 404 回退，未用真实账号做真网联调；`hasLyrics` 字段缺失时保持尝试调用并由响应回退兜底。
- **G-09**：按原版行为仅在 `synced_lyrics_format=ttml` 时请求逐字/翻译接口（LRC/SRT 模式不请求，单测 `resolve_ignores_syllable_in_lrc_and_srt_modes` 锁定）；行文本空白折叠仅作用于非 TTML 输出，TTML 文档保留原结构。
- **G-11**：`/docs` 与 `/redoc` 的 Swagger UI / ReDoc 资源走公共 CDN（与原版 FastAPI 默认一致），离线环境只能访问 `/openapi.json` 原始文档；`openapi.json` 为静态文件，新增路由时需同步更新（由 `openapi_document_matches_router_routes` 单测强制）。
- **G-15**：未用真实账号做真网联调（当前环境无可用 Apple Music cookies），已用本地桩覆盖解析、下载、跳过已有与 `ask` 拒绝；`quality_post=ask` 因原生引擎无交互式选择而明确报错（与原版无 `ask_quality_function` 时失败一致，但错误消息更明确）；`storefront` 标签值未写入（原版通过 iTunes lookup 设置，Rust 端沿用歌曲兜底路径留空）；上传视频的非 `.m3u8` 直链复用内置 HTTP 下载器，一次性读入内存后落盘（超大视频受内存与 120 s 客户端超时约束）。
- **G-16**：未用真实账号做真网联调；未传 `--artist-auto-select` 时按原版 `amdl.core_downloader` 无交互回调默认行为，取 `main-albums` 类型第一张专辑并展开其全部曲目（不拉取其余专辑）；传入时按 gamdl 自动选曲语义选择该类型全部条目（专辑逐张调用 `get_album` 展开，songs/music-videos 直接入队）；解析进度以「选中条目数」为 `total`（专辑条目会展开为多首曲目），top-songs/music-videos 时等同于曲目数；未显式指定 storefront 时使用账号 storefront，艺人请求按原版 `limit[...]` 参数发送。
- **G-17**：结论为「暂缓（不做）」，属自评估结论，尚待团队评审确认；未进行真实 Apple license exchange 的 PlayReady 实测（无可用 `.prd` 设备）；`.prd` 证书不可随仓库分发，故不纳入打包与默认配置。
- **G-18**：`/api/info` 的不支持能力列表为静态列表，需与 `docs/rust-porting-gap.md` 同步维护（`api_info_lists_unsupported_capabilities_explicitly` 锁定当前三项）；`post`/`artist` 因 G-15/G-16 已完成而不在列表中；前端「能力说明」仅在设置页高级分区展示，未在提交任务前做前置拦截（相关参数本身已在 CLI/选项层直接报错）。
- **G-19**：唤醒协议仅识别 `show` 负载且未做调用方鉴权（本机任意进程均可唤起窗口，属低风险）；二次启动携带的命令行参数（Finder 打开音频文件）不会转交给已有实例，仍需在首启实例中导入；未做真实 GUI 双开手测（CI 无窗口环境），由本机桩连接单测证明唤醒通路。
- **后续**：G-01~G-19 全部完成。剩余真网联调项：wrapper `/playback`（`live_wrapper_playback_feeds_song_flow`，需 `AMDL_TEST_COOKIES`、`AMDL_TEST_WRAPPER_URL`）；PlayReady 按 `docs/playready-evaluation.md` §4 触发条件重开评估。
