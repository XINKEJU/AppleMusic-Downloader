"use client";

import { useI18n } from "../i18n";

export default function HowToInstallDependencies({ onBack }: { onBack: () => void }) {
  const { t, locale } = useI18n();

  const deps = [
    {
      name: t("install.ffmpeg"),
      desc: t("install.ffmpeg.desc"),
      platforms: [
        {
          os: t("install.ffmpeg.win"),
          steps: [
            t("install.ffmpeg.win.step1"),
            t("install.ffmpeg.win.step2"),
            t("install.ffmpeg.win.step3"),
            t("install.ffmpeg.win.step4"),
          ],
        },
        {
          os: t("install.ffmpeg.mac"),
          steps: [
            t("install.ffmpeg.mac.step1"),
            t("install.ffmpeg.mac.step2"),
            t("install.ffmpeg.mac.step3"),
          ],
        },
        {
          os: t("install.ffmpeg.linux"),
          steps: [
            t("install.ffmpeg.linux.step1"),
            t("install.ffmpeg.linux.step2"),
          ],
        },
      ],
    },
    {
      name: t("install.mp4box"),
      desc: t("install.mp4box.desc"),
      platforms: [
        {
          os: t("install.mp4box.win"),
          steps: [
            t("install.mp4box.win.step1"),
            t("install.mp4box.win.step2"),
          ],
        },
        {
          os: t("install.mp4box.mac"),
          steps: [
            t("install.mp4box.mac.step1"),
            t("install.mp4box.mac.step2"),
          ],
        },
        {
          os: t("install.mp4box.linux"),
          steps: [
            t("install.mp4box.linux.step1"),
            t("install.mp4box.linux.step2"),
          ],
        },
      ],
    },
    {
      name: t("install.nm3u8dlre"),
      desc: t("install.nm3u8dlre.desc"),
      platforms: [
        {
          os: t("install.nm3u8dlre.win"),
          steps: [
            t("install.nm3u8dlre.win.step1"),
            t("install.nm3u8dlre.win.step2"),
          ],
        },
        {
          os: t("install.nm3u8dlre.mac"),
          steps: [
            t("install.nm3u8dlre.mac.step1"),
            t("install.nm3u8dlre.mac.step2"),
            t("install.nm3u8dlre.mac.step3"),
          ],
        },
        {
          os: t("install.nm3u8dlre.linux"),
          steps: [
            t("install.nm3u8dlre.linux.step1"),
            t("install.nm3u8dlre.linux.step2"),
            t("install.nm3u8dlre.linux.step3"),
          ],
        },
      ],
    },
  ];

  return (
    <div className="content-surface">
      <div className="page-wrap is-narrow">
        {/* ── Header ── */}
        <div className="install-head">
          <button
            onClick={onBack}
            className="icon-btn"
            aria-label={t("install.back")} title={t("install.back")}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
          <h2 className="text-[19px] font-bold tracking-[-0.01em]" style={{ color: "var(--text-heading)" }}>
            {t("install.title")}
          </h2>
        </div>

        {/* ── Content ── */}
        {deps.map((dep) => (
          <section key={dep.name} className="install-dep">
            <h3 className="install-dep-name">{dep.name}</h3>
            <p className="install-dep-desc">{dep.desc}</p>
            <div className="install-grid">
              {dep.platforms.map((p) => (
                <div key={p.os} className="install-platform">
                  <div className="install-os">{p.os}</div>
                  <ol className="install-steps">
                    {p.steps.map((step, i) => (
                      <li key={i} className="install-step">
                        <span className="install-step-num">{i + 1}.</span>
                        <span>{step}</span>
                      </li>
                    ))}
                  </ol>
                </div>
              ))}
            </div>
          </section>
        ))}

        {/* ── Verify hint ── */}
        <div className="install-verify">{t("install.verify")}</div>

        {/* ── Dolby Atmos / macOS native-lite ── */}
        <section className="install-dep" style={{ marginTop: 28 }}>
          <h3 className="install-dep-name">
            {locale === "zh" ? "Dolby Atmos 原版（macOS 原生，无需 Docker）" : "Dolby Atmos Lossless (macOS native, no Docker)"}
          </h3>
          <p className="install-dep-desc">
            {locale === "zh"
              ? "Atmos 是 FairPlay 双密钥流。macOS 原生服务在 Apple Silicon 上直接加载 Apple Music Android arm64 库，导出经校验的 AES-128-CBC 密钥后由本软件在本机硬件解密；不需要 Docker、Linux 虚拟机或自己准备 APK。仅需你本人登录 Apple ID。"
              : "Atmos uses FairPlay dual-key streams. The macOS native service loads Apple Music's Android arm64 libraries directly on Apple Silicon, exports a self-verified AES-128-CBC key, and this app decrypts locally with hardware AES — no Docker, Linux VM or APK needed. Only your own Apple ID sign-in is required."}
          </p>
          <ol className="install-steps">
            {(locale === "zh"
              ? [
                  "在项目根目录执行 bash scripts/setup-atmos-native.sh；脚本会下载并 SHA-256 校验官方 macOS arm64 运行时（约 32 MB）。",
                  "按提示输入 Apple ID 与密码（不回显、不落盘），如有双重认证按提示输入 6 位验证码；会话仅保存在本机 ~/.amdl-native/session。",
                  "脚本会启动后台常驻服务（127.0.0.1:12340）并自动写入软件设置，可运行 bash scripts/setup-atmos-native.sh status 随时查看状态。",
                  "在「设置 → Dolby Atmos 原版 · macOS 原生」点「检测连接」，看到「✓ 已就绪」后选择 Atmos 原版即可下载；非 Atmos 歌曲自动回退 AAC (web)。",
                ]
              : [
                  "Run bash scripts/setup-atmos-native.sh in the project root; it downloads and SHA-256 verifies the official macOS arm64 runtime (~32 MB).",
                  "Enter your Apple ID and hidden password when prompted, plus the 6-digit 2FA code if required; the session stays local in ~/.amdl-native/session.",
                  "The script starts a background service (127.0.0.1:12340) and saves the address in app settings; use bash scripts/setup-atmos-native.sh status anytime.",
                  "Click Test connection under Settings → Dolby Atmos Lossless · macOS Native; once Ready is shown, select Atmos and download. Non-Atmos songs fall back to AAC (web).",
                ]
            ).map((step, i) => (
              <li key={i} className="install-step">
                <span className="install-step-num">{i + 1}.</span>
                <span>{step}</span>
              </li>
            ))}
          </ol>
          <p className="install-dep-desc" style={{ marginTop: 10 }}>
            {locale === "zh"
              ? "跨平台备选：若使用 Intel Mac 或远程 Linux 服务器，仍可在下方「备选 · Wrapper v2」中配置 Docker 容器或远程服务。"
              : "Cross-platform fallback: on Intel Macs or a remote Linux server, configure the Docker/remote wrapper-v2 option below."}
          </p>
        </section>
      </div>
    </div>
  );
}