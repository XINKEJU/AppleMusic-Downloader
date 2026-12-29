# 改进清单与修复对齐台账

> 基线版本：`2.5.1`（`src/amdl/__init__.py`）  
> 基线验证：`PYTHONPATH=src .venv/bin/python -m unittest discover -s tests -v` → 37 项通过  
> 用途：把代码审查发现的全部问题集中登记，逐项修复并回填状态，避免「清单与代码不一致」。

状态定义：`待修复` / `进行中` / `已修复` / `部分修复（附说明）`。

---

## 一、P0 — 安全、部署阻断与入口一致性

### P0-1 API 无鉴权，且 `/api/dependencies` 可执行任意程序

- **证据**：`src/amdl/server.py:104-112`（`allow_origins=["*"]`）、`375-430`（`_find_executable` 对 `custom_path` 直接 `subprocess.run`）、`545-552`（查询参数直达）；`Dockerfile:28`（`--host 0.0.0.0`）；`README.md:154` 推荐 `--host 0.0.0.0`。
- **实测**：`GET /api/dependencies?ffmpeg_path=<临时脚本>` 后，脚本被执行并生成 marker 文件（参数 `-version`）。`/api/tasks` 同时接受任意 `cookies_path` 与 `output_path`。
- **影响**：服务一旦暴露到非可信网络，等同远程命令执行 + 凭证读取/任意目录写入。
- **修复方案**：
  1. 新增 `AMDL_API_TOKEN` 鉴权中间件（支持 `Authorization: Bearer <token>` 与 `X-AMDL-Token`）；非回环监听（如 `0.0.0.0`）且未配置 token 时拒绝启动，避免默认裸奔；桌面/本机 `127.0.0.1` 默认无需 token，保持零配置体验。
  2. `_find_executable` 的自定义路径仅接受已知二进制文件名（ffmpeg / ffprobe / MP4Box / N_m3u8DL-RE），拒绝任意脚本；版本探测加超时并禁止执行非白名单程序。
  3. 文档补充公网部署鉴权要求。
- **状态**：已修复 — `ApiAccessMiddleware` + `_check_api_access`（`/api/health` 放行）、WebSocket 同源校验、`_ALLOWED_EXECUTABLE_NAMES` 白名单、`run_server` 非回环告警；新增 `tests/test_security.py`

### P0-2 pip 安装后数据目录落到 Python 安装目录

- **证据**：`src/amdl/dependency_manager.py:38-59`：`BASE_DIR = Path(__file__).resolve().parent.parent.parent`，非 frozen 时直接作为 `DATA_DIR`。
- **影响**：`pip install applemusic-dl` 后 `DATA_DIR` 指向 `lib/python3.x/`，`settings.json`、`bin/`、`temp/` 写入解释器目录；系统级安装时因权限不足失败。
- **修复方案**：区分「源码开发树」（存在 `pyproject.toml` 与 `src/amdl`）与「已安装包」；后者改用平台用户数据目录，并支持 `AMDL_DATA_DIR` 覆盖；同时保留对旧 `BASE_DIR/settings.json` 的兼容读取。
- **状态**：已修复 — `_get_data_dir()` 支持 `AMDL_DATA_DIR`，已安装包使用 OS 用户数据目录，源码树保持项目根

### P0-3 CLI 与 GUI/API 两套下载管线，增强能力不一致

- **证据**：`src/amdl/cli.py:104-145` 直接透传给 `gamdl.cli.main`，仅注入播放列表解析日志；`src/amdl/core_downloader.py:575-1164` 的时长校验、3 次重试、分页补全、逐字/翻译 TTML、封面降级、格式转换在 CLI 中不生效。
- **影响**：同一软件三种入口下载结果不同，CLI 用户拿不到 2.5.x 的核心修复。
- **修复方案**：在 `core_downloader.py` 抽出可复用的 `install_cli_enhancements()`，以幂等方式把接口/下载器增强挂到 `gamdl.cli.cli` 的类上；`cli.py` 调用它后再透传，保留 gamdl 全部 CLI 参数。
- **状态**：已修复 — `install_cli_enhancements()` 覆盖分页、封面降级与容错、TTML/逐字歌词、线程化 `download_stream`、时长校验与 3 次重试；`cli._passthrough_to_gamdl` 调用

### P0-4 取消任务不终止正在运行的子进程

- **证据**：`src/amdl/task_manager.py:226-240` 仅 `task._future.cancel()`；`src/amdl/core_downloader.py:954-995` 的 yt-dlp 线程与 `subprocess.run` 不受协程取消影响；`docs/fix-report-2026-07-30.md:90-92` 与 `rebuild.md:112-115` 已标注残留。
- **影响**：取消大任务后下载仍在后台进行并写入半成品文件。
- **修复方案**：引入取消事件与活动进程注册表；`_nm3u8_download_sync`、ffmpeg 转换使用可终止的 `Popen`（`start_new_session`）；yt-dlp 通过 `progress_hooks` 检查取消标志主动中断；`cancel_task` 触发终止与临时文件清理。
- **状态**：已修复 — `_ACTIVE_PROCESSES` / `terminate_active_processes()`、`cancel_event`、`DownloadCancelled`、`progress_hooks` 与 `TaskManager.cancel_task` 联动（局限：ffprobe 短探测仍使用 `subprocess.run`）

---

## 二、P1 — 正确性、性能与前后端对齐

### P1-1 前端 12 处请求硬编码 `/api/...`，设置保存无防抖

- **证据**：`settings.tsx:16,41,48,61,83,101`、`download.tsx:44,66`、`i18n.tsx:284,299`、`theme.tsx:34,49` 绕过 `apiUrl()`（仅 `service.tsx` 6 处使用）；`download.tsx:56-73` 在 `setForm` 更新函数内每次按键直接 `POST /api/settings`。
- **影响**：配置 `NEXT_PUBLIC_API_URL` 的静态部署中，设置/主题/语言/依赖检测全部失效；StrictMode 下重复 POST，输入期产生写放大与乱序覆盖。
- **修复方案**：所有 fetch 统一走 `apiUrl()`；设置保存改为去抖的副作用（300ms），移出 `setForm` updater。
- **状态**：已修复 — 12 处全部改为 `apiUrl()`；`download.tsx` / `settings.tsx` 设置保存 300ms 去抖且移出 updater；`tsc`/`lint`/`build` 通过

### P1-2 后端 WebSocket 闲置，轮询每 3 秒全量拉取日志且无内存上界

- **证据**：`server.py:639-664` 有 `/api/ws/{task_id}`；`queue.tsx:16-24` 仍 3 秒轮询 `GET /api/tasks`；`server.py:594-601` 返回所有任务的完整 `logs`；`task_manager.py:108,152` 的 `logs` 列表与 `_tasks` 字典无上界。
- **影响**：日志越多请求越肥、内存持续增长，重启后任务记录全丢。
- **修复方案**：`GET /api/tasks?include_logs=false`（默认不含日志），展开任务时按需拉 `GET /api/tasks/{id}`；`task.logs` 改 `deque(maxlen=2000)`；已结束任务仅保留最近 50 条。
- **状态**：已修复 — 后端默认不含日志、按需详情、日志 deque 上界与任务保留上界；`queue.tsx` 仅展开时拉日志；`useItemProgress` 消费 WS 细粒度进度

### P1-3 自定义 `ffmpeg_path` 不生效，ffprobe 未在依赖检测中体现

- **证据**：`core_downloader.py:915` 硬编码 `_resolve_bin("ffmpeg")`，参数 `ffmpeg_path`（583 行）仅用于转换且 `task_manager.py:356-396` 未传递；`_validate_media_duration`（302-328）强依赖 ffprobe，`server.py:545-552` 只检查 ffmpeg/MP4Box/N_m3u8DL-RE。
- **影响**：设置页指定的 FFmpeg 路径被忽略；缺少 ffprobe 时每首歌都因「无法校验时长」失败，且依赖页无提示。
- **修复方案**：新增 `_resolve_ffmpeg(ffmpeg_path)` 优先使用用户配置；`task_manager` 透传 `ffmpeg_path`；`/api/dependencies` 增加 `ffprobe` 检测项。
- **状态**：已修复 — `_resolve_ffmpeg()` + `task_manager` 透传 + `/api/dependencies` 与 `download-progress` 增加 ffprobe（设置页依赖状态列表自动纳入 `allDepsOk`）

### P1-4 打包版相对 `cookies_path` 校验与执行阶段解析不一致

- **证据**：`server.py:219-231` 先查 `DATA_DIR / v`；`task_manager.py:39-64,346-349` 对 `cookies_path` 只做 `p.resolve()`（依赖 cwd）。
- **影响**：macOS `.app` 以 `cwd="/"` 启动时，用户填写的 `cookies.txt`（位于 DATA_DIR）校验通过却在下载阶段解析为 `/cookies.txt` 而失败。
- **修复方案**：`_resolve_task_path` 对 `cookies_path` 优先解析 `DATA_DIR / p`，再回退 cwd。
- **状态**：已修复 — `_resolve_task_path` 对 `cookies_path` 解析到 `data_dir`（与 `_validate_cookies` 一致）

### P1-5 格式转换失败被吞，且转换后保留双份文件

- **证据**：`core_downloader.py:1150-1161` 仅 `log.error`，不计入 `errors`；`converter.py:273-304` 的 `convert_file_list` 成功后不删除源文件（与 `convert_downloaded_files` 行为不同），失败返回已转换列表而非失败明细。
- **影响**：转换出错仍报「全部完成」；选择 MP3 后同时残留 `.m4a` 与 `.mp3`。
- **修复方案**：`convert_file_list` 返回 `(converted, failed)`，成功后删除源文件、失败保留源文件；`_download_urls_async` 把失败计入 `errors` 并输出汇总。
- **状态**：已修复 — `convert_file_list` 返回 `(converted, failed)`、成功替换源文件、失败保留并计入 `errors`；转换使用已解析的 `_ff_path`

### P1-6 下载逐首串行、进度仅在整首完成后推进

- **证据**：`core_downloader.py:1024-1037`（先收集全部 items）、`1044-1148`（串行 `await dl.download(item)`）、`1086-1089`（仅按 completed/total 回调）。
- **影响**：大专辑吞吐低，进度条在单曲下载期间长时间不动。
- **修复方案**：新增可选并发下载（默认 2，信号量控制，进度回调线程安全）；yt-dlp 增加 `progress_hooks` 上报当前曲目下载比例，WebSocket 广播 `item_percent`/`current_title`。
- **状态**：已修复 — `max_concurrent_downloads`（API/前端默认 2，上限 16）、`asyncio.gather` + 信号量、yt-dlp `progress_hooks` → `item_progress` 事件并在队列行展示

---

## 三、P2 — 架构与工程化

### P2-1 下载参数四处重复定义

- **证据**：`server.py:119-303`（`DownloadRequest` + 7 个校验器）、`task_manager.py:356-396`（35 行 `kwargs.get`）、`core_downloader.py:575-616`（40+ 关键字参数）、`service.tsx:14-37`（`FormState`）。
- **影响**：新增一个参数要改 4 处，易漏传（P1-3 即由此产生）。
- **修复方案**：新建 `src/amdl/options.py` 定义唯一 `DownloadOptions`（含全部校验器），`server.DownloadRequest = DownloadOptions`，`task_manager` 直接持有 `DownloadOptions`，`core_downloader.run_download(opts, ...)` 为统一入口，保留 `_download_urls_async(**kwargs)` 兼容包装。
- **状态**：已修复 — `options.py` 为唯一模型；`server.DownloadRequest` 为别名；`task_manager` 遍历模型字段解析路径；`core_downloader.run_download` 自动透传匹配参数

### P2-2 死代码、无效参数与依赖声明不同步

- **证据**：`disable_music_video_skip` 在 `server.py:152` / `core_downloader.py:608` / `task_manager.py:388` 接收但 gamdl 3.9.1 无此参数；`enums.py:16` `PostQuality` 与 `converter.py:174,244` 两个函数无调用点；`requirements.txt:10` 无条件装 `pywebview`（`pyproject.toml:20-23` 为可选 extra）；代码直接导入 `httpx`/`yt_dlp` 但 `pyproject.toml` 未显式声明。
- **修复方案**：移除无效参数（保留 API 兼容的忽略字段并注明）；补齐 `pyproject.toml` 显式依赖；同步 `requirements.txt`；标记/清理无调用死代码。
- **状态**：已修复 — `pyproject.toml` 显式声明 `httpx` / `yt-dlp`；`requirements.txt` 改为 `-e .` + `pywebview`；`disable_music_video_skip` 与 `PostQuality` 标注为兼容保留/废弃，无调用转换函数保留为公共 API

### P2-3 依赖自动下载缺少流式处理与完整性校验

- **证据**：`dependency_manager.py:392-491` 把整包读入 `io.BytesIO`；无 sha256 校验；`dest.exists()` 即跳过，无版本升级；`tarfile.extract` 未限制成员路径。
- **影响**：下载 FFmpeg（100MB+）时内存峰值高；无法发现损坏或被替换的二进制；恶意 tar 成员可越界写文件。
- **修复方案**：流式写入临时文件再解压；tar 提取使用安全过滤（校验成员路径不逃逸）；提供可选 SHA-256 校验清单；原子替换目标二进制。
- **状态**：已修复 — 流式下载临时文件 + 单成员安全解压 + `AMDL_DEP_SHA256_FILE` 可选校验（默认无清单，需运维配置后再校验校验和）

### P2-4 文档、版本号与 Dockerfile 滞后

- **证据**：`docs/api.md` 仍写 `2.0.0` 与 2.5.0 已移除的 `AAC_ALAC`/`AAC_256K`；`CHANGELOG.md` 最新为 2.5.0（代码 2.5.1）；`README.md:170,226` 宣称 WebSocket 实时进度但前端未使用；`Dockerfile` 无 HEALTHCHECK、无数据卷、未装 MP4Box / N_m3u8DL-RE、未说明鉴权。
- **修复方案**：同步 API 文档与 CHANGELOG；README 补充鉴权与 WebSocket 实际状态；Dockerfile 增加 HEALTHCHECK、volume 与环境变量说明。
- **状态**：已修复 — `docs/api.md` 对齐 2.5.1、`CHANGELOG.md` 增加 2.5.1、`README.md` 补充鉴权与环境变量、`Dockerfile` 增加 HEALTHCHECK 与 `/data` 卷

---

## 四、修复对齐记录

| 批次 | 涵盖条目 | 验证方式 | 完成日期 |
|---|---|---|---|
| 第 1 批（P0） | P0-1 ~ P0-4 | `tests/test_security.py`、`tests/test_fixes.py` + 全量 unittest | 2026-12-29 |
| 第 2 批（P1） | P1-1 ~ P1-6 | 单元测试 + `tsc --noEmit` + `npm run lint` + `npm run build` | 2026-12-29 |
| 第 3 批（P2） | P2-1 ~ P2-4 | `tests/test_fixes.py` + 文档/Dockerfile 核对 | 2026-12-29 |

最终验证：`PYTHONPATH=src .venv/bin/python -m unittest discover -s tests` → **51 项通过**（原 37 项 + 新增 14 项）；`compileall` 通过；前端 `tsc --noEmit`、`eslint`、`next build` 全部通过。

> 已知约束与残余事项：
> 1. `rebuild.md` 约定「不改动前端 UI 视觉与交互」；本次修复仅涉及前后端数据层、后端逻辑与文档，未调整组件样式与布局（队列页仅新增一行单曲进度文本）。
> 2. SHA-256 完整性校验需运维提供 `AMDL_DEP_SHA256_FILE` 清单后才生效；未配置时仍依赖 HTTPS 下载。
> 3. ffprobe 短时探测仍使用 `subprocess.run`（有 60s 超时，但不纳入活动进程终止注册表）；自定义 ffprobe 路径不会随 `ffmpeg_path` 自动推导，需在依赖检测/环境中单独可达。
> 4. 平台限制：Windows 实机回归（yt-dlp / N_m3u8DL-RE 双模式）无法在 macOS 本机替代，仍需在 Windows 发布前执行。
