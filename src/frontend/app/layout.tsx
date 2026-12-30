import type { Metadata } from "next";
import Providers from "./Providers";
import "./globals.css";

export const metadata: Metadata = {
  title: "Apple Music",
  description: "Apple Music player and downloader",
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="zh-CN" className="h-full antialiased" suppressHydrationWarning>
      <head>
        {/* Apply the stored theme before first paint to avoid a flash of the wrong scheme.
            Also tag the Tauri/macOS host so the overlay title bar chrome is laid out
            correctly from the very first frame (no jump after hydration). */}
        <script
          dangerouslySetInnerHTML={{
            __html:
              "(function(){try{var t=localStorage.getItem('amdl_theme');if(t==='light'||t==='dark'){document.documentElement.setAttribute('data-theme',t);}if(window.__TAURI_INTERNALS__){document.documentElement.classList.add('is-tauri');if(/Mac/i.test(navigator.platform||navigator.userAgent||'')){document.documentElement.classList.add('is-tauri-macos');}}}catch(e){}})();",
          }}
        />
      </head>
      <body className="min-h-full">
        <Providers>{children}</Providers>
      </body>
    </html>
  );
}
