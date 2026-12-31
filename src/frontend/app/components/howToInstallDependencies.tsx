"use client";

import { useState, useRef, useCallback } from "react";
import { useI18n } from "../i18n";

const SHELL_COMMANDS = [
  "brew install ffmpeg",
  "sudo apt install ffmpeg",
  "ffmpeg -version",
  "brew install gpac",
  "sudo apt install gpac",
  "MP4Box -version",
  "N_m3u8DL-RE --version",
];

const COPYABLE_TOKENS = [
  ...SHELL_COMMANDS,
  "C:\\ffmpeg\\bin",
  "C:\\ffmpeg",
  "/usr/local/bin",
  "N_m3u8DL-RE_win-x64.zip",
  "N_m3u8DL-RE_osx-arm64.tar.gz",
  "N_m3u8DL-RE_linux-x64.tar.gz",
].sort((a, b) => b.length - a.length);

async function writeClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* fall through to execCommand */
  }
  try {
    const el = document.createElement("textarea");
    el.value = text;
    el.style.position = "fixed";
    el.style.opacity = "0";
    document.body.appendChild(el);
    el.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}

function CopyIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <rect x="9" y="9" width="13" height="13" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </svg>
  );
}

export default function HowToInstallDependencies({ onBack }: { onBack: () => void }) {
  const { t, locale } = useI18n();
  const [copied, setCopied] = useState<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const handleCopy = useCallback(async (text: string, key: string) => {
    const ok = await writeClipboard(text);
    setCopied(ok ? key : "failed");
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => setCopied(null), 1600);
  }, []);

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
        {deps.map((dep, di) => (
          <section key={dep.name} className="install-dep">
            <h3 className="install-dep-name">{dep.name}</h3>
            <p className="install-dep-desc">{dep.desc}</p>
            <div className="install-grid">
              {dep.platforms.map((p, pi) => {
                const platformCommands = p.steps
                  .map((step) => SHELL_COMMANDS.find((cmd) => step.includes(cmd)))
                  .filter((cmd): cmd is string => Boolean(cmd));
                const allKey = `all-${di}-${pi}`;
                return (
                  <div key={p.os} className="install-platform">
                    <div className="install-os-row">
                      <div className="install-os">{p.os}</div>
                      {platformCommands.length > 0 && (
                        <button
                          type="button"
                          className="install-copy-all"
                          title={locale === "zh" ? "复制本栏全部命令" : "Copy all commands here"}
                          onClick={() => void handleCopy(platformCommands.join("\n"), allKey)}
                        >
                          {copied === allKey ? `✓ ${t("install.copied")}` : t("install.copy_all")}
                        </button>
                      )}
                    </div>
                    <ol className="install-steps">
                      {p.steps.map((step, i) => {
                        const token = COPYABLE_TOKENS.find((cand) => step.includes(cand));
                        const stepKey = `step-${di}-${pi}-${i}`;
                        const at = token ? step.indexOf(token) : -1;
                        return (
                          <li key={i} className="install-step">
                            <span className="install-step-num">{i + 1}.</span>
                            <span className="install-step-text">
                              {token ? (
                                <>
                                  {step.slice(0, at)}
                                  <span className="install-cmd-wrap">
                                    <code className="install-cmd">{token}</code>
                                    <button
                                      type="button"
                                      className="install-copy"
                                      title={copied === stepKey ? t("install.copied") : t("install.copy")}
                                      aria-label={`${t("install.copy")} ${token}`}
                                      onClick={() => void handleCopy(token, stepKey)}
                                    >
                                      {copied === stepKey ? "✓" : <CopyIcon />}
                                    </button>
                                  </span>
                                  {step.slice(at + token.length)}
                                </>
                              ) : (
                                step
                              )}
                            </span>
                          </li>
                        );
                      })}
                    </ol>
                  </div>
                );
              })}
            </div>
          </section>
        ))}

        {/* ── Verify hint ── */}
        <div className="install-verify">{t("install.verify")}</div>

        {/* ── Dolby Atmos ── */}
        <section className="install-dep" style={{ marginTop: 28 }}>
          <h3 className="install-dep-name">
            {locale === "zh" ? "Dolby Atmos 原版" : "Dolby Atmos Lossless"}
          </h3>
          <p className="install-dep-desc">
            {locale === "zh"
              ? "登录 Apple ID 后即可下载 Dolby Atmos 原版，无需额外配置。"
              : "Sign in with your Apple ID to download Dolby Atmos Lossless — no extra setup required."}
          </p>
          <ol className="install-steps">
            {(locale === "zh"
              ? [
                  "打开「设置 → Apple ID · Atmos」。",
                  "输入 Apple ID 和密码，按提示完成双重认证。",
                  "状态显示「✓ 已就绪」后即可下载。",
                ]
              : [
                  "Open Settings → Apple ID · Atmos.",
                  "Enter your Apple ID and password, then complete two-factor authentication.",
                  "When Ready is shown, you can download Dolby Atmos tracks.",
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
