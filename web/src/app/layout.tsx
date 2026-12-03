import type { Metadata } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "voice-gateway · 管理台",
  description: "OpenAI 兼容语音网关运维控制台（LAN / Tailscale :8092）",
};

const THEME_BOOT_SCRIPT = `
(function() {
  try {
    var mode = localStorage.getItem('vg_theme');
    var dark = mode === 'dark' || (!mode && window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    document.documentElement.classList.toggle('dark', !!dark);
  } catch (e) {}
})();
`;

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="zh-CN" suppressHydrationWarning>
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_BOOT_SCRIPT }} />
      </head>
      <body className="antialiased selection:bg-primary selection:text-primary-foreground">
        {children}
      </body>
    </html>
  );
}
