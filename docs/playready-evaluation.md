# PlayReady（`--drm-backend playready` / `--prd-path`）可行性评估

> 对应任务：G-17。结论日期：2027-01-01。评估对象：Rust 原生引擎（`rust/crates/amdl-core`）是否接入 PlayReady CDM。
> 结论：**暂缓，不在当前版本实现**；保持 CLI 的明确报错，并在 `/api/info` 中显式标注为不支持能力（G-18）。

## 1. 结论摘要

| 维度 | 结论 |
|---|---|
| 是否移植 | **暂缓（不做）** |
| 直接理由 | ① 本仓库原版 `amdl` 应用层从未暴露或使用 PlayReady，不构成功能对齐缺口；② 需要用户自备 `.prd` 设备证书，无法随仓库分发；③ Rust 侧只有第三方 0.x crate，依赖较重且成熟度有限 |
| 保留动作 | CLI 遇到 `--drm-backend playready` / `--prd-path` 继续给出明确错误；`/api/info` 增加 `supported_drm_backends` 与 `unsupported_capabilities`（见 G-18） |
| 重新评估触发条件 | Apple 对 Widevine 的许可策略变化、或产品明确要求支持外部 PlayReady 设备、或 `playready` crate 达到 1.x 且依赖收敛 |
| 若要做的工作量 | 约 **3–4 人日**（不含用户侧 `.prd` 设备获取与真网联调的不确定性） |

## 2. 现状核查

### 2.1 原版 Python 应用层并未使用 PlayReady

| 位置 | 事实 |
|---|---|
| `src/amdl/options.py` | `DownloadOptions` 只有 `wvd_path`，没有 `drm_backend` / `prd_path` |
| `src/amdl/core_downloader.py` | 调用 `AppleMusicBaseInterface.create(wvd_path=...)`，未传 `drm_backend`，即默认 `WIDEVINE`；解密分支只检查 `audio_track.widevine_pssh` |
| `src/amdl/*.py` | 全仓检索 `playready` / `prd_path` 无命中 |

PlayReady 只存在于上游依赖 **gamdl 3.9** 的库与 CLI 中：

| gamdl 位置 | 事实 |
|---|---|
| `gamdl/interface/enums.py` | `DrmBackend.WIDEVINE → com.widevine.alpha`，`DrmBackend.PLAYREADY → com.microsoft.playready` |
| `gamdl/interface/base.py` | `create_cdm(wvd_path, prd_path, drm_backend)`：选 PlayReady 时要求 `prd_path`，`PlayReadyCdm.from_device(PlayReadyDevice.load(prd_path))` |
| `gamdl/interface/base.py` | `_get_playready_decryption_key`：`reconstruct_playready_wrm_header` → `cdm.get_license_challenge`（返回 XML，base64 后提交）→ `get_license_exchange(key_system="com.microsoft.playready")` → 响应 base64 解码为 UTF-8 XML → `cdm.parse_license` → `cdm.get_keys` |
| `gamdl/interface/base.py` | `reconstruct_playready_wrm_header`：取 PSSH 末段 base64；解码长度非 16 字节时按 PlayReady PSSH 解析 WRM header，等于 16 字节时按 `UUID.bytes_le` 构造 `WRMHEADER` 4.3.0.0 XML |

因此，本仓库 Rust CLI 里的 `--drm-backend` / `--prd-path` 是对齐 **gamdl CLI** 的参数面（见 G-05），而不是对齐 `amdl` 应用层的能力。当前 Rust 实现已经在 `amdl-cli/src/main.rs` 对二者给出 `not supported by the native engine yet` 的明确错误。

### 2.2 Rust 侧已有基础与缺口

| 项 | 现状 | 位置 |
|---|---|---|
| PlayReady PSSH 提取 | 已解析 `#EXT-X-KEY:KEYFORMAT="com.microsoft.playready"` 写入 `StreamInfo.playready_pssh`（歌曲与音乐视频均有） | `amdl-core/src/interface.rs`（`PLAYREADY_KEYFORMAT`、`get_drm_uri_from_m3u8_keys`、`StreamInfo`） |
| license exchange | 已接受任意 `key_system` 字符串，无需改动即可提交 `com.microsoft.playready` | `AppleMusicApi::get_license_exchange`（`apple_music.rs`） |
| CDM 抽象 | 仅 `WidevineCdm` / `WidevineSession`，`get_widevine_decryption_key` 硬编码 `com.widevine.alpha`；具体实现绑定 `widevine 0.2` + 内置 `default.wvd` | `interface.rs`、`widevine_cdm.rs` |
| 下载解密计划 | `DecryptPlan::Widevine/FairPlay` 与 `MvPlan::Widevine/FairPlay`，无 PlayReady 分支 | `download.rs` |
| CLI | `--drm-backend playready`、`--prd-path` 直接报未支持 | `amdl-cli/src/main.rs` |
| 选项结构 | 无 `drm_backend` / `prd_path` 字段 | `options.rs` |

## 3. 若实施：技术路径

### 3.1 依赖选型

| 候选 | 版本/许可 | 评估 |
|---|---|---|
| [`playready`](https://crates.io/crates/playready)（[playready-rs](https://codeberg.org/dobo/playready-rs)） | 0.4.0（2026-07-21），MIT OR Apache-2.0 OR CC-BY-4.0，edition 2024，MSRV 1.88，约 3.6k 行，总下载约 5.0k | **唯一可行候选**。pyplayready 的 Rust 重实现，提供 `Device::from_prd`、`Cdm::from_device`、`Pssh` / `WrmHeader`、`Cdm::get_license_challenge(wrm_header, custom_data)`、`Cdm::get_keys_from_challenge_response(&response) -> Vec<(KeyId, ContentKey)>`，与本项目需要的 challenge/response 流程一一对应。仓库工具链为 rustc 1.100.1，满足 MSRV。主要顾虑：未到 1.0、单一维护者；依赖 19 个 crate，其中 `aes ^0.9`、`cbc ^0.2`、`sha2 ^0.11`、`p256 ^0.14`、`rand ^0.10` 与本工作区现有 `aes 0.8` / `cbc 0.1` / `sha2 0.10` 形成重复大版本，还会引入 `elastic-elgamal =0.4.0-beta.1` 这类 beta 依赖，增大构建体积与供应链面。 |
| [`oximedia-drm`](https://crates.io/crates/oximedia-drm) 0.1.6 | Apache-2.0 | 面向"自建许可证服务器/策略管理"的框架，PlayReady 只是 feature 模块的一部分，不是面向 Apple 许可证交换的客户端 CDM，**不推荐**。 |

### 3.2 改动点与估算

| 工作项 | 主要文件 | 估算 |
|---|---|---|
| 引入 `playready` crate，封装 `PlayReadyCdm`（`Device::from_prd` → `Cdm::from_device`，challenge 返回 XML 字符串 → base64，响应 base64 → UTF-8 XML → 取 key/KID） | 新增 `amdl-core/src/playready_cdm.rs`、`amdl-core/Cargo.toml` | 0.5–1 人日 |
| DRM 抽象按后端分流：将 `WidevineCdm`/`get_widevine_decryption_key` 泛化为按 `drm_backend` 选择 PSSH 字段与 `key_system`；实现 `reconstruct_playready_wrm_header`（含 16 字节 KID → `WRMHEADER` 4.3.0.0） | `interface.rs` | 0.5–1 人日 |
| 下载链路：`DownloadContext` 携带后端与设备；`DecryptPlan` / `MvPlan` 增加 PlayReady 分支（歌曲、音乐视频的视频轨与音轨） | `download.rs`、`engine.rs` | 0.5–1 人日 |
| 参数与暴露面：`DownloadOptions` 增加 `drm_backend` / `prd_path`；去掉 CLI 硬拒绝并加入"playready 需同时给 `--prd-path`"校验；`/api/info` 同步 | `options.rs`、`amdl-cli/src/main.rs`、`lib.rs` | 0.5 人日 |
| 验证：本地桩可覆盖 challenge 生成与 license 解析流程；真网联调需要可用 cookies 与**合法来源的 `.prd`**，CI 无法覆盖 | 测试 | 1 人日（真网部分依赖外部设备） |
| **合计** | | **3–4 人日** |

### 3.3 合规与运维约束（关键否决项）

1. **设备证书不可分发**：现有 Widevine 内置的 `default.wvd` 是 gamdl 随包分发的 Android Studio 虚拟设备；PlayReady 没有等价的公开测试设备，`.prd`（SL2000/SL3000 等）必须由用户自行提供，来源合法性无法由项目保证，与 `DISCLAIMER.md` / `SECURITY.md` 的定位存在冲突。
2. **真网可用性未验证**：Apple 的 license exchange 端点接受 `key-system` 字段，但 Apple Music 是否对当前账号/店面稳定签发 PlayReady 许可，本项目没有实测证据。
3. **收益有限**：现有路径已覆盖 Widevine（`widevine` crate + `default.wvd`）与 wrapper 模式（`/playback` 返回 `skd://` FairPlay key + CENC）；PlayReady 仅在 Widevine 不可用时作为备选，当前无已知故障触发。

## 4. 决策与后续

- **决策**：暂缓实现。保留 `interface.rs` 中已有的 PlayReady PSSH 提取与 `get_license_exchange` 的通用 `key_system` 参数，作为未来接入点；CLI 继续对 `playready` 相关参数给出明确错误；`/api/info` 中通过 `unsupported_capabilities` 显式列出 `playready`，并在 `supported_drm_backends` 中只声明 `widevine`。
- **重新评估触发条件**（任一满足即可重开任务）：
  1. Apple 停止签发 Widevine 许可，或内置 L3 设备被大范围吊销；
  2. 产品需求明确要求支持用户自备的 PlayReady 设备；
  3. `playready` crate 发布 1.x 且依赖收敛（特别是 `aes` / `cbc` / `sha2` 与本工作区对齐）。
- **关联文档**：`docs/rust-porting-gap.md`、`docs/rust-porting-tasks.md`（G-05、G-17、G-18）。

## 5. 参考来源

- crates.io：<https://crates.io/crates/playready>（0.4.0，2026-07-21，MIT OR Apache-2.0 OR CC-BY-4.0，MSRV 1.88）
- docs.rs：<https://docs.rs/playready/latest/playready/>（`Device::from_prd`、`Cdm::from_device`、`get_license_challenge`、`get_keys_from_challenge_response`）
- 仓库：<https://codeberg.org/dobo/playready-rs>
- 本仓库：`src/amdl/options.py`、`src/amdl/core_downloader.py`、`.venv/.../gamdl/interface/base.py`、`rust/crates/amdl-core/src/interface.rs`、`widevine_cdm.rs`、`download.rs`、`rust/crates/amdl-cli/src/main.rs`
