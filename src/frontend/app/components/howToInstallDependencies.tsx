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
                  "原生解密引擎已内置在 macOS 版应用中，无需安装 Docker、Linux 虚拟机、外部脚本或自备 APK；打开软件即可自动管理。",
                  "进入「设置 → Dolby Atmos 原版 · macOS 原生」，在 Apple ID 登录栏输入账号与密码；凭据仅发往本机内置引擎，不写入软件配置文件。",
                  "如提示双重认证，输入 6 位验证码；登录后内置引擎会自动在本机回环地址启动，退出应用时自动关闭。",
                  "看到「✓ 已就绪」后选择 Atmos 原版即可下载；非 Atmos 歌曲自动回退 AAC (web)。",
                ]
              : [
                  "The native decryption engine is bundled inside the macOS app — no Docker, Linux VM, external script, or APK needed. The app manages it automatically.",
                  "Open Settings → Dolby Atmos Lossless · macOS Native and sign in with your Apple ID; credentials go only to the local bundled engine.",
                  "Enter the 6-digit 2FA code if prompted. Once signed in, the bundled engine starts on a local loopback port and stops when the app quits.",
                  "Once Ready is shown, select Atmos and download. Non-Atmos songs fall back to AAC (web).",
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