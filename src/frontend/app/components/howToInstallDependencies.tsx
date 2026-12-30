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

        {/* ── Dolby Atmos / wrapper-v2 ── */}
        <section className="install-dep" style={{ marginTop: 28 }}>
          <h3 className="install-dep-name">
            {locale === "zh" ? "Dolby Atmos 原版（wrapper-v2 0.0.2）" : "Dolby Atmos original (wrapper-v2 0.0.2)"}
          </h3>
          <p className="install-dep-desc">
            {locale === "zh"
              ? "Atmos 是 FairPlay 双密钥流，需要本机 Linux 容器提供解密服务。除自备安装包与 Apple ID 登录外，可一键完成配置。"
              : "Atmos uses FairPlay dual-key streams and needs a local Linux container for decryption. Everything except your own APK and Apple ID sign-in can be set up in one script."}
          </p>
          <ol className="install-steps">
            {(locale === "zh"
              ? [
                  "安装 Docker Desktop for Mac（brew install --cask docker-desktop）并启动，等待菜单栏鲸鱼图标就绪。",
                  "自行合法取得 Apple Music for Android 3.6.0-beta build 1109 安装包（.apk / .apkm），放到 ~/.amdl-wrapper-v2/apple-music.apk。",
                  "在项目目录执行 bash scripts/setup-atmos-wrapper.sh；脚本会检出 0.0.2、校验原生库、构建容器并引导登录 Apple ID。",
                  "重启本软件，或在「设置 → Dolby Atmos 原版 · Wrapper v2」点「检测连接」，看到「✓ 已就绪」即可下载 Atmos 原版。",
                ]
              : [
                  "Install and launch Docker Desktop for Mac (brew install --cask docker-desktop).",
                  "Place your own legally obtained Apple Music for Android 3.6.0-beta build 1109 package at ~/.amdl-wrapper-v2/apple-music.apk.",
                  "Run bash scripts/setup-atmos-wrapper.sh in the project root; it checks out 0.0.2, verifies native libraries, builds the container and guides Apple ID sign-in.",
                  "Restart this app or click Test connection under Settings → Dolby Atmos · Wrapper v2; once Ready is shown, Atmos downloads work.",
                ]
            ).map((step, i) => (
              <li key={i} className="install-step">
                <span className="install-step-num">{i + 1}.</span>
                <span>{step}</span>
              </li>
            ))}
          </ol>
        </section>
      </div>
    </div>
  );
}