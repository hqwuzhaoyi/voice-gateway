"use client";

import {
  Activity,
  AudioWaveform,
  Command,
  KeyRound,
  LayoutDashboard,
  Lock,
  Menu,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  ScrollText,
  Server,
  SlidersHorizontal,
  Sun,
} from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { Button } from "@/components/motion/button/base";
import { CommandPalette, type CommandItem } from "@/components/motion/command-palette";
import { Drawer } from "@/components/motion/drawer";
import { RefreshButton } from "@/components/motion/refresh-button";
import { cn } from "@/lib/utils";
import { NAV_ITEMS, type TabId, formatUptime } from "./types";

interface AppShellProps {
  activeTab: TabId;
  onTabChange: (tab: TabId) => void;
  version: string;
  uptimeSecs: number;
  activeKeys: number;
  totalKeys: number;
  onRefresh: () => Promise<void>;
  onLock: () => Promise<void>;
  onOpenAddKey: () => void;
  children: ReactNode;
}

const ICONS: Record<TabId, typeof LayoutDashboard> = {
  overview: LayoutDashboard,
  providers: KeyRound,
  routing: SlidersHorizontal,
  gateway: Server,
  logs: ScrollText,
};

export function AppShell({
  activeTab,
  onTabChange,
  version,
  uptimeSecs,
  activeKeys,
  totalKeys,
  onRefresh,
  onLock,
  onOpenAddKey,
  children,
}: AppShellProps) {
  const [collapsed, setCollapsed] = useState(false);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [isDark, setIsDark] = useState(false);

  useEffect(() => {
    setIsDark(document.documentElement.classList.contains("dark"));
  }, []);

  const toggleTheme = () => {
    const next = !isDark;
    setIsDark(next);
    document.documentElement.classList.toggle("dark", next);
    try {
      localStorage.setItem("vg_theme", next ? "dark" : "light");
    } catch {
      // ignore storage errors
    }
  };

  const currentNav = NAV_ITEMS.find((n) => n.id === activeTab) ?? NAV_ITEMS[0];

  const commandItems: CommandItem[] = [
    ...NAV_ITEMS.map((item) => ({
      id: `nav-${item.id}`,
      label: `切换到「${item.label}」`,
      group: "页面导航",
      hint: item.hint,
      icon: ICONS[item.id],
      onSelect: () => onTabChange(item.id),
    })),
    {
      id: "action-add-key",
      label: "添加上游协议通道",
      group: "快捷操作",
      icon: KeyRound,
      onSelect: () => {
        onTabChange("providers");
        onOpenAddKey();
      },
    },
    {
      id: "action-gateway-tokens",
      label: "创建网关密钥 / 复制入口地址",
      group: "快捷操作",
      icon: Server,
      onSelect: () => {
        onTabChange("gateway");
      },
    },
    {
      id: "action-refresh",
      label: "立即刷新网关状态",
      group: "快捷操作",
      icon: Activity,
      onSelect: () => {
        void onRefresh();
      },
    },
    {
      id: "action-theme",
      label: isDark ? "切换为浅色主题" : "切换为深色主题",
      group: "外观与会话",
      icon: isDark ? Sun : Moon,
      onSelect: toggleTheme,
    },
    {
      id: "action-lock",
      label: "锁定并退出登录",
      group: "外观与会话",
      icon: Lock,
      onSelect: () => {
        void onLock();
      },
    },
  ];

  const renderSidebarInner = (mobile: boolean) => (
    <div className="flex h-full flex-col">
      <div className="flex items-center gap-2.5 h-9 px-2 mb-3 overflow-hidden">
        <div className="h-6 w-6 rounded-[6px] border border-border bg-card grid place-items-center text-foreground shrink-0">
          <AudioWaveform className="h-3.5 w-3.5" />
        </div>
        <div
          className={cn(
            "flex items-baseline gap-1.5 min-w-0 whitespace-nowrap transition-opacity duration-150",
            !mobile && collapsed && "opacity-0 w-0 overflow-hidden pointer-events-none",
          )}
        >
          <span className="font-semibold text-[14px] tracking-tight text-foreground">
            voice-gateway
          </span>
          <span className="mono text-[11px] text-muted-foreground">v{version}</span>
        </div>
      </div>

      <nav className="flex flex-col gap-1 flex-1" aria-label="主导航">
        {NAV_ITEMS.map((item) => {
          const Icon = ICONS[item.id];
          const active = activeTab === item.id;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => {
                onTabChange(item.id);
                if (mobile) setMobileNavOpen(false);
              }}
              title={!mobile && collapsed ? item.label : undefined}
              className={cn(
                "flex items-center gap-2.5 h-[34px] px-2.5 rounded-[8px] border text-[13.5px] font-medium whitespace-nowrap transition-colors text-left cursor-pointer",
                !mobile && collapsed && "justify-center px-0",
                active
                  ? "bg-card text-foreground border-border shadow-[0_1px_2px_oklch(0_0_0/0.04)]"
                  : "border-transparent text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
              )}
            >
              <Icon className="h-4 w-4 shrink-0" />
              <span
                className={cn(
                  "truncate",
                  !mobile && collapsed && "opacity-0 w-0 overflow-hidden",
                )}
              >
                {item.label}
              </span>
            </button>
          );
        })}
      </nav>

      <div className="mt-auto pt-2.5 px-2 pb-1 border-t border-sidebar-border flex flex-col gap-1.5 text-xs text-muted-foreground">
        <div
          className={cn(
            "flex items-center gap-2 min-h-[20px] whitespace-nowrap",
            !mobile && collapsed && "justify-center",
          )}
        >
          <span
            className={cn(
              "h-2 w-2 rounded-full shrink-0",
              activeKeys > 0 ? "bg-[var(--status-ok-fg)]" : "bg-[var(--status-warn-fg)]",
            )}
          />
          <span
            className={cn(
              "truncate",
              !mobile && collapsed && "opacity-0 w-0 overflow-hidden",
            )}
          >
            {activeKeys}/{totalKeys} Key 活跃 · {formatUptime(uptimeSecs)}
          </span>
        </div>

        <div
          className={cn(
            "flex items-center gap-2 min-h-[20px] whitespace-nowrap mono text-[11px]",
            !mobile && collapsed && "opacity-0 w-0 overflow-hidden",
          )}
        >
          <span>API :8091</span>
          <span>·</span>
          <span>Admin :8092</span>
        </div>

        <button
          type="button"
          onClick={() => {
            if (mobile) setMobileNavOpen(false);
            void onLock();
          }}
          title={!mobile && collapsed ? "锁定管理台" : undefined}
          className={cn(
            "mt-1 flex items-center gap-2 h-8 px-2 rounded-[8px] text-xs text-muted-foreground hover:bg-sidebar-accent hover:text-foreground transition-colors cursor-pointer",
            !mobile && collapsed && "justify-center px-0",
          )}
        >
          <Lock className="h-3.5 w-3.5 shrink-0" />
          <span
            className={cn(
              !mobile && collapsed && "opacity-0 w-0 overflow-hidden",
            )}
          >
            锁定退出
          </span>
        </button>
      </div>
    </div>
  );

  return (
    <div className="flex min-h-screen w-full bg-sidebar">
      {/* Desktop Sidebar */}
      <aside
        className={cn(
          "hidden md:flex flex-col sticky top-0 h-screen shrink-0 py-3 px-2.5 bg-sidebar text-sidebar-foreground select-none transition-[width] duration-200",
          collapsed ? "w-14 px-2" : "w-56",
        )}
      >
        {renderSidebarInner(false)}
      </aside>

      {/* Mobile Navigation Drawer */}
      <Drawer
        open={mobileNavOpen}
        onOpenChange={setMobileNavOpen}
        side="left"
        ariaLabel="导航菜单"
        className="w-64 p-3 bg-sidebar"
      >
        {renderSidebarInner(true)}
      </Drawer>

      {/* Main Inset Surface */}
      <div className="flex-1 min-w-0 p-2 md:pl-0 flex">
        <div className="flex-1 min-w-0 bg-background border border-border rounded-[12px] flex flex-col overflow-clip">
          {/* Topbar */}
          <header className="h-12 shrink-0 border-b border-border px-3 sm:px-4 flex items-center justify-between gap-2 bg-background">
            <div className="flex items-center gap-2 min-w-0">
              <button
                type="button"
                aria-label="展开导航"
                onClick={() => setMobileNavOpen(true)}
                className="md:hidden h-8 w-8 rounded-[8px] border border-border bg-background grid place-items-center text-muted-foreground hover:text-foreground cursor-pointer shrink-0"
              >
                <Menu className="h-4 w-4" />
              </button>
              <button
                type="button"
                aria-label={collapsed ? "展开侧边栏" : "收起侧边栏"}
                onClick={() => setCollapsed((c) => !c)}
                className="hidden md:grid h-8 w-8 rounded-[8px] border border-transparent hover:border-border hover:bg-muted place-items-center text-muted-foreground hover:text-foreground cursor-pointer shrink-0 transition-colors"
              >
                {collapsed ? (
                  <PanelLeftOpen className="h-4 w-4" />
                ) : (
                  <PanelLeftClose className="h-4 w-4" />
                )}
              </button>
              <h1 className="text-[14px] font-semibold tracking-tight text-foreground truncate">
                {currentNav.label}
              </h1>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={() => setPaletteOpen(true)}
                className="hidden sm:inline-flex items-center gap-2 h-8 px-2.5 rounded-[8px] border border-border bg-background hover:bg-muted/60 text-xs text-muted-foreground transition-colors cursor-pointer"
              >
                <Command className="h-3 w-3" />
                <span>命令跳转</span>
                <kbd className="mono text-[10px] px-1 py-0.5 rounded bg-muted text-foreground/80">
                  ⌘K
                </kbd>
              </button>

              <RefreshButton
                sound={false}
                onRefresh={onRefresh}
                labels={{
                  refresh: "刷新",
                  refreshing: "刷新中",
                  updated: "已同步",
                }}
                className="h-8 px-2.5 rounded-[8px] text-xs border border-border bg-background text-foreground hover:bg-muted/60"
              />

              <Button
                variant="outline"
                size="icon"
                sound={false}
                aria-label={isDark ? "切换浅色主题" : "切换深色主题"}
                onClick={toggleTheme}
                className="h-8 w-8 rounded-[8px]"
              >
                {isDark ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
              </Button>
            </div>
          </header>

          {/* Content */}
          <main className="flex-1 p-4 sm:p-5 overflow-x-hidden">
            {children}
          </main>
        </div>
      </div>

      {/* Command Palette */}
      <CommandPalette
        items={commandItems}
        open={paletteOpen}
        onOpenChange={setPaletteOpen}
        placeholder="搜索页面或快捷操作…"
        emptyMessage="未找到匹配命令"
        labels={{
          dialog: "命令面板",
          list: "可用命令",
          results: "结果",
          navigate: "选择",
          select: "执行",
          dismiss: "关闭",
        }}
      />
    </div>
  );
}
