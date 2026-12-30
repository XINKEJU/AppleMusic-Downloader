"use client";

import { I18nProvider } from "./i18n";
import { ThemeProvider } from "./theme";
import { ToastProvider } from "./components/Toast";
import { AppStoreProvider } from "./appStore";
import type { ReactNode } from "react";

export default function Providers({ children }: { children: ReactNode }) {
  return (
    <ThemeProvider>
      <I18nProvider>
        <ToastProvider>
          <AppStoreProvider>{children}</AppStoreProvider>
        </ToastProvider>
      </I18nProvider>
    </ThemeProvider>
  );
}