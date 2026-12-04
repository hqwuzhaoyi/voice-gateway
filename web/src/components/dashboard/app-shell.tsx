"use client";

import {
  Activity,
  AudioWaveform,
  Command,
  KeyRound,
  Languages,
  LayoutDashboard,
  Lock,
  Moon,
  PanelLeft,
  ScrollText,
  Server,
  SlidersHorizontal,
  Sun,
} from "lucide-react";
import { useState, type ReactNode } from "react";
import { ActionSwapIcon } from "@/components/motion/action-swap";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import {
  AnimatedSidebar,
  AnimatedSidebarContent,
  AnimatedSidebarFooter,
  AnimatedSidebarGroup,
  AnimatedSidebarHeader,
  AnimatedSidebarInset,
  AnimatedSidebarMenu,
  AnimatedSidebarMenuButton,
  AnimatedSidebarMenuItem,
  AnimatedSidebarProvider,
  AnimatedSidebarRail,
  AnimatedSidebarTrigger,
  useAnimatedSidebar,
} from "@/components/motion/animated-sidebar";
import { CommandPalette, type CommandItem } from "@/components/motion/command-palette";
import { RefreshButton } from "@/components/motion/refresh-button";
import { useThemeToggle } from "@/components/motion/theme-toggle";
import { Tooltip, TooltipProvider } from "@/components/motion/tooltip";
import { useAppI18n } from "@/lib/app-i18n";
import { cn } from "@/lib/utils";
import { formatUptime, getNavItems, type TabId } from "./types";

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

function MaybeRailTooltip({
  label,
  show,
  children,
}: {
  label: ReactNode;
  show: boolean;
  children: ReactNode;
}) {
  if (!show) return <>{children}</>;
  return (
    <Tooltip content={label} side="right" sideOffset={8}>
      <span className="block w-full">{children}</span>
    </Tooltip>
  );
}

function SidebarInner({
  activeTab,
  onTabChange,
  version,
  uptimeSecs,
  activeKeys,
  totalKeys,
  onOpenPalette,
  onLock,
}: {
  activeTab: TabId;
  onTabChange: (tab: TabId) => void;
  version: string;
  uptimeSecs: number;
  activeKeys: number;
  totalKeys: number;
  onOpenPalette: () => void;
  onLock: () => Promise<void>;
}) {
  const sidebar = useAnimatedSidebar();
  const { lang, toggleLang, tr } = useAppI18n();
  const { isDark, mounted, toggle: toggleTheme } = useThemeToggle({
    variant: "circle",
    start: "bottom-left",
  });

  const navItems = getNavItems(lang);
  const railCollapsed = !sidebar.open && !sidebar.isMobile;
  const portsDetail = `API :8091 · Admin :8092 · v${version}`;
  const themeLabel =
    mounted && isDark ? tr("浅色主题", "Light Mode") : tr("深色主题", "Dark Mode");
  const nextLangBadge = lang === "zh" ? "中文" : "EN";

  return (
    <>
      <AnimatedSidebarHeader className="px-3 pt-3 pb-2">
        <div
          className={cn(
            "flex items-center gap-2.5 h-9 overflow-hidden",
            railCollapsed && "justify-center",
          )}
        >
          <div className="h-7 w-7 rounded-[8px] border border-border bg-card grid place-items-center text-foreground shrink-0">
            <AudioWaveform className="h-3.5 w-3.5" />
          </div>
          {!railCollapsed ? (
            <div className="flex items-baseline gap-1.5 min-w-0 whitespace-nowrap">
              <span className="font-semibold text-[14px] tracking-tight text-foreground">
                voice-gateway
              </span>
              <span className="mono text-[11px] text-muted-foreground">
                v{version}
              </span>
            </div>
          ) : null}
        </div>
      </AnimatedSidebarHeader>

      <AnimatedSidebarContent className="px-2 py-1">
        <AnimatedSidebarGroup className="px-0 py-0">
          <AnimatedSidebarMenu>
            {navItems.map((item) => {
              const Icon = ICONS[item.id];
              const active = activeTab === item.id;
              return (
                <AnimatedSidebarMenuItem key={item.id}>
                  <MaybeRailTooltip label={item.label} show={railCollapsed}>
                    <AnimatedSidebarMenuButton
                      icon={<Icon className="h-4 w-4" />}
                      isActive={active}
                      onSelect={() => onTabChange(item.id)}
                      className="px-2.5 text-[13.5px]"
                    >
                      {item.label}
                    </AnimatedSidebarMenuButton>
                  </MaybeRailTooltip>
                </AnimatedSidebarMenuItem>
              );
            })}
          </AnimatedSidebarMenu>
        </AnimatedSidebarGroup>
      </AnimatedSidebarContent>

      <AnimatedSidebarFooter className="border-sidebar-border px-2 py-2.5 gap-2">
        {railCollapsed ? (
          <Tooltip
            content={`${activeKeys}/${totalKeys} ${tr("通道在线", "active")} · ${formatUptime(uptimeSecs, lang)} · ${portsDetail}`}
            side="right"
            sideOffset={8}
          >
            <div
              role="status"
              aria-label={tr("网关运行状态", "Gateway status")}
              className="flex h-8 w-full items-center px-2.5 rounded-full"
            >
              <span className="grid size-5 shrink-0 place-items-center">
                <span
                  className={cn(
                    "h-2.5 w-2.5 rounded-full",
                    activeKeys > 0
                      ? "bg-[var(--status-ok-fg)]"
                      : "bg-[var(--status-warn-fg)]",
                  )}
                />
              </span>
            </div>
          </Tooltip>
        ) : (
          <Tooltip content={portsDetail} side="right" sideOffset={8}>
            <div className="flex items-center justify-between gap-2 rounded-[10px] border border-sidebar-border bg-card/70 px-2.5 py-1.5">
              <AnimatedBadge
                size="sm"
                status={activeKeys > 0 ? "success" : "warning"}
                pulse={activeKeys > 0}
              >
                {activeKeys}/{totalKeys} {tr("活跃", "active")}
              </AnimatedBadge>
              <span className="mono tabular text-[11px] text-muted-foreground truncate">
                {formatUptime(uptimeSecs, lang)}
              </span>
            </div>
          </Tooltip>
        )}

        <AnimatedSidebarMenu>
          <AnimatedSidebarMenuItem>
            <MaybeRailTooltip
              label={`${tr("命令跳转", "Commands")} (⌘K)`}
              show={railCollapsed}
            >
              <AnimatedSidebarMenuButton
                icon={<Command className="h-4 w-4" />}
                badge={
                  <kbd className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
                    ⌘K
                  </kbd>
                }
                onSelect={onOpenPalette}
                className="px-2.5 text-[13px]"
              >
                {tr("命令跳转", "Commands")}
              </AnimatedSidebarMenuButton>
            </MaybeRailTooltip>
          </AnimatedSidebarMenuItem>

          <AnimatedSidebarMenuItem>
            <MaybeRailTooltip label={themeLabel} show={railCollapsed}>
              <AnimatedSidebarMenuButton
                icon={
                  mounted ? (
                    <ActionSwapIcon
                      value={isDark ? "dark" : "light"}
                      animation="blur"
                      className="h-4 w-4"
                    >
                      {isDark ? (
                        <Sun className="h-4 w-4" />
                      ) : (
                        <Moon className="h-4 w-4" />
                      )}
                    </ActionSwapIcon>
                  ) : (
                    <Moon className="h-4 w-4" />
                  )
                }
                onSelect={toggleTheme}
                className="px-2.5 text-[13px]"
              >
                {themeLabel}
              </AnimatedSidebarMenuButton>
            </MaybeRailTooltip>
          </AnimatedSidebarMenuItem>

          <AnimatedSidebarMenuItem>
            <MaybeRailTooltip
              label={tr("切换语言 (中文 / English)", "Language (中文 / EN)")}
              show={railCollapsed}
            >
              <AnimatedSidebarMenuButton
                icon={<Languages className="h-4 w-4" />}
                badge={
                  <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
                    {nextLangBadge}
                  </span>
                }
                onSelect={toggleLang}
                className="px-2.5 text-[13px]"
              >
                {tr("界面语言", "Language")}
              </AnimatedSidebarMenuButton>
            </MaybeRailTooltip>
          </AnimatedSidebarMenuItem>

          <AnimatedSidebarMenuItem>
            <MaybeRailTooltip
              label={tr("锁定退出", "Lock")}
              show={railCollapsed}
            >
              <AnimatedSidebarMenuButton
                icon={<Lock className="h-4 w-4" />}
                onSelect={() => void onLock()}
                className="px-2.5 text-[13px]"
              >
                {tr("锁定退出", "Lock")}
              </AnimatedSidebarMenuButton>
            </MaybeRailTooltip>
          </AnimatedSidebarMenuItem>
        </AnimatedSidebarMenu>
      </AnimatedSidebarFooter>
    </>
  );
}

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
  const [paletteOpen, setPaletteOpen] = useState(false);
  const { lang, toggleLang, tr } = useAppI18n();
  const { isDark, toggle: toggleTheme } = useThemeToggle({
    variant: "circle",
    start: "bottom-left",
  });

  const navItems = getNavItems(lang);
  const currentNav = navItems.find((n) => n.id === activeTab) ?? navItems[0];

  const commandItems: CommandItem[] = [
    ...navItems.map((item) => ({
      id: `nav-${item.id}`,
      label: tr(`切换到「${item.label}」`, `Go to ${item.label}`),
      group: tr("页面导航", "Navigation"),
      hint: item.hint,
      icon: ICONS[item.id],
      onSelect: () => onTabChange(item.id),
    })),
    {
      id: "action-add-key",
      label: tr("添加供应商通道", "Add Provider Channel"),
      group: tr("快捷操作", "Quick Actions"),
      icon: KeyRound,
      onSelect: () => {
        onTabChange("providers");
        onOpenAddKey();
      },
    },
    {
      id: "action-gateway-tokens",
      label: tr("创建网关密钥 / 复制入口地址", "Create Gateway Token / Copy Endpoint"),
      group: tr("快捷操作", "Quick Actions"),
      icon: Server,
      onSelect: () => {
        onTabChange("gateway");
      },
    },
    {
      id: "action-refresh",
      label: tr("立即刷新网关状态", "Refresh Gateway State"),
      group: tr("快捷操作", "Quick Actions"),
      icon: Activity,
      onSelect: () => {
        void onRefresh();
      },
    },
    {
      id: "action-theme",
      label: isDark
        ? tr("切换为浅色主题", "Switch to Light Mode")
        : tr("切换为深色主题", "Switch to Dark Mode"),
      group: tr("外观与语言", "Preferences"),
      icon: isDark ? Sun : Moon,
      onSelect: toggleTheme,
    },
    {
      id: "action-lang",
      label: tr("切换界面语言 (中文 / English)", "Switch Language (中文 / English)"),
      group: tr("外观与语言", "Preferences"),
      icon: Languages,
      onSelect: toggleLang,
    },
    {
      id: "action-lock",
      label: tr("锁定并退出登录", "Lock & Sign Out"),
      group: tr("外观与语言", "Preferences"),
      icon: Lock,
      onSelect: () => {
        void onLock();
      },
    },
  ];

  return (
    <TooltipProvider delay={180}>
      <AnimatedSidebarProvider
        defaultOpen
        style={{
          "--sidebar-width": "14.5rem",
          "--sidebar-width-icon": "3.75rem",
          "--sidebar-width-mobile": "17rem",
        }}
        className="bg-sidebar text-foreground"
      >
        <AnimatedSidebar
          variant="inset"
          collapsible="icon"
          ariaLabel={tr("主导航", "Main navigation")}
          panelClassName="bg-sidebar text-sidebar-foreground m-0 h-svh rounded-none"
        >
          <SidebarInner
            activeTab={activeTab}
            onTabChange={onTabChange}
            version={version}
            uptimeSecs={uptimeSecs}
            activeKeys={activeKeys}
            totalKeys={totalKeys}
            onOpenPalette={() => setPaletteOpen(true)}
            onLock={onLock}
          />
          <AnimatedSidebarRail />
        </AnimatedSidebar>

        <AnimatedSidebarInset className="border border-border overflow-clip md:peer-data-[variant=inset]:rounded-[12px]">
          <header className="h-12 shrink-0 border-b border-border px-3 sm:px-4 flex items-center justify-between gap-2 bg-background">
            <div className="flex items-center gap-2 min-w-0">
              <AnimatedSidebarTrigger className="h-8 w-8 rounded-[8px] border border-transparent hover:border-border hover:bg-muted text-muted-foreground hover:text-foreground shrink-0">
                <PanelLeft className="h-4 w-4" />
              </AnimatedSidebarTrigger>
              <h1 className="text-[14px] font-semibold tracking-tight text-foreground truncate">
                {currentNav.label}
              </h1>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <RefreshButton
                sound={false}
                onRefresh={onRefresh}
                labels={{
                  refresh: tr("刷新", "Refresh"),
                  refreshing: tr("刷新中", "Refreshing"),
                  updated: tr("已同步", "Synced"),
                }}
                className="h-8 px-2.5 rounded-[8px] text-xs border border-border bg-background text-foreground hover:bg-muted/60"
              />
            </div>
          </header>

          <div className="flex-1 p-4 sm:p-5 overflow-x-hidden">{children}</div>
        </AnimatedSidebarInset>

        <CommandPalette
          items={commandItems}
          open={paletteOpen}
          onOpenChange={setPaletteOpen}
        />
      </AnimatedSidebarProvider>
    </TooltipProvider>
  );
}
