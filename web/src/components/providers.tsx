"use client";

import { ThemeProvider } from "next-themes";
import type { ReactNode } from "react";
import { AppLocaleProvider } from "@/lib/app-i18n";

export function Providers({ children }: { children: ReactNode }) {
  return (
    <ThemeProvider
      attribute="class"
      defaultTheme="system"
      enableSystem
      storageKey="vg_theme"
      disableTransitionOnChange={false}
    >
      <AppLocaleProvider>{children}</AppLocaleProvider>
    </ThemeProvider>
  );
}
