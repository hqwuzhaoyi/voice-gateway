"use client";

import { MotionConfig } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { AppShell } from "@/components/dashboard/app-shell";
import { AuthGate } from "@/components/dashboard/auth-gate";
import { LogDetailDrawer } from "@/components/dashboard/log-detail-drawer";
import { getNavItems, type TabId } from "@/components/dashboard/types";
import { useAppI18n } from "@/lib/app-i18n";
import { GatewayView } from "@/components/dashboard/views/gateway-view";
import { LogsView } from "@/components/dashboard/views/logs-view";
import { OverviewView } from "@/components/dashboard/views/overview-view";
import { ProvidersView } from "@/components/dashboard/views/providers-view";
import { RoutingView } from "@/components/dashboard/views/routing-view";
import {
  AnimatedToastStack,
  useAnimatedToastStack,
} from "@/components/motion/animated-toast-stack";
import {
  api,
  setUnauthorizedHandler,
  type AdminSettings,
  type AuthState,
  type ChannelItem,
  type GatewayInfoData,
  type ModelAliasItem,
  type OverviewData,
  type ProviderSummaryItem,
  type RequestLogItem,
  type RouteGroupItem,
} from "@/lib/api";

function parseInitialTab(): TabId {
  if (typeof window === "undefined") return "overview";
  const params = new URLSearchParams(window.location.search);
  const view = params.get("view");
  const raw = params.get("tab") ?? view;
  if (view === "groups") {
    return "routing";
  }
  const items = getNavItems("zh");
  if (raw && items.some((n) => n.id === raw)) {
    return raw as TabId;
  }
  return "overview";
}

function parseInitialRoutingSubTab(): "groups" | "live" {
  if (typeof window === "undefined") return "groups";
  const params = new URLSearchParams(window.location.search);
  const view = params.get("view");
  if (view === "groups") return "groups";
  if (view === "routing") return "live";
  return "groups";
}

export default function HomePage() {
  const { tr } = useAppI18n();
  const [auth, setAuth] = useState<AuthState | null>(null);
  const [activeTab, setActiveTab] = useState<TabId>("overview");
  const [initialRoutingSubTab, setInitialRoutingSubTab] = useState<"groups" | "live">("groups");
  const [overview, setOverview] = useState<OverviewData | null>(null);
  const [channels, setChannels] = useState<ChannelItem[]>([]);
  const [aliases, setAliases] = useState<ModelAliasItem[]>([]);
  const [routeGroups, setRouteGroups] = useState<RouteGroupItem[]>([]);
  const [providerSummaries, setProviderSummaries] = useState<ProviderSummaryItem[]>([]);
  const [gatewayInfo, setGatewayInfo] = useState<GatewayInfoData | null>(null);
  const [settings, setSettings] = useState<AdminSettings | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [selectedLog, setSelectedLog] = useState<RequestLogItem | null>(null);
  const [addDrawerRequested, setAddDrawerRequested] = useState(false);

  const {
    toasts,
    showToast,
    dismissToast,
    pause,
    resume,
  } = useAnimatedToastStack({ defaultDuration: 3800, limit: 4 });

  const notify = useCallback(
    (status: "success" | "error" | "info", title: string, description?: string) => {
      showToast({ status, title, description });
    },
    [showToast],
  );

  const handleTabChange = useCallback((tab: TabId) => {
    setActiveTab(tab);
    if (typeof window !== "undefined") {
      const url = new URL(window.location.href);
      url.searchParams.set("tab", tab);
      window.history.replaceState(null, "", url.toString());
    }
  }, []);

  const loadAll = useCallback(async () => {
    const [ov, chs, als, rgs, psum, gw, st] = await Promise.all([
      api.overview(),
      api.listChannels(),
      api.listAliases(),
      api.listRouteGroups(),
      api.providersSummary(),
      api.gatewayInfo(),
      api.getSettings(),
    ]);
    setOverview(ov);
    setChannels(chs.channels);
    setAliases(als.aliases);
    setRouteGroups(rgs.groups);
    setProviderSummaries(psum.providers);
    setGatewayInfo(gw);
    setSettings(st);
    setRefreshTick((n) => n + 1);
  }, []);

  const checkAuthAndLoad = useCallback(async () => {
    try {
      const me = await api.authMe();
      setAuth(me);
      if (me.authenticated) {
        await loadAll();
      }
    } catch (err) {
      notify(
        "error",
        tr("无法连接网关后台", "Cannot connect to gateway admin"),
        err instanceof Error ? err.message : undefined,
      );
    }
  }, [loadAll, notify, tr]);

  useEffect(() => {
    setActiveTab(parseInitialTab());
    setInitialRoutingSubTab(parseInitialRoutingSubTab());
    setUnauthorizedHandler(() => {
      setAuth((prev) =>
        prev ? { ...prev, authenticated: false } : { authenticated: false, auth_configured: true, auth_source: "ADMIN_PASSWORD" },
      );
    });
    void checkAuthAndLoad();
    return () => setUnauthorizedHandler(null);
  }, [checkAuthAndLoad]);

  const handleLock = async () => {
    try {
      await api.logout();
    } catch {
      // ignore network error on logout
    }
    setAuth((prev) =>
      prev ? { ...prev, authenticated: false } : { authenticated: false, auth_configured: true, auth_source: "ADMIN_PASSWORD" },
    );
  };

  return (
    <MotionConfig reducedMotion="user">
      {!auth ? (
        <div className="min-h-screen flex items-center justify-center bg-sidebar text-xs text-muted-foreground mono">
          {tr("正在连接 voice-gateway :8092…", "Connecting to voice-gateway :8092…")}
        </div>
      ) : !auth.authenticated ? (
        <AuthGate
          authConfigured={auth.auth_configured}
          authSource={auth.auth_source}
          onAuthenticated={() => {
            setAuth((prev) =>
              prev ? { ...prev, authenticated: true } : { authenticated: true, auth_configured: true, auth_source: "ADMIN_PASSWORD" },
            );
            void loadAll();
          }}
        />
      ) : !overview || !settings ? (
        <div className="min-h-screen flex items-center justify-center bg-sidebar text-xs text-muted-foreground mono">
          {tr("加载网关运行态数据…", "Loading gateway telemetry…")}
        </div>
      ) : (
        <AppShell
          activeTab={activeTab}
          onTabChange={handleTabChange}
          version={overview.version}
          uptimeSecs={overview.uptime_secs}
          activeKeys={overview.total_active_channels ?? overview.active_keys + overview.openai_active_keys}
          totalKeys={overview.total_channels ?? overview.total_keys + overview.openai_total_keys}
          onRefresh={loadAll}
          onLock={handleLock}
          onOpenAddKey={() => {
            handleTabChange("providers");
            setAddDrawerRequested(true);
          }}
        >
          {activeTab === "overview" ? (
            <OverviewView
              data={overview}
              onNavigate={handleTabChange}
              onSelectLog={setSelectedLog}
              onOpenAddKey={() => {
                handleTabChange("providers");
                setAddDrawerRequested(true);
              }}
            />
          ) : null}

          {activeTab === "providers" ? (
            <ProvidersView
              channels={channels}
              providerSummaries={providerSummaries}
              settings={settings}
              month={overview.month}
              pricingYear={overview.pricing_year}
              addDrawerRequested={addDrawerRequested}
              onAddDrawerConsumed={() => setAddDrawerRequested(false)}
              onDataChanged={loadAll}
              notify={notify}
            />
          ) : null}

          {activeTab === "routing" ? (
            <RoutingView
              routeGroups={routeGroups}
              aliases={aliases}
              providerSummaries={providerSummaries}
              channels={channels}
              overview={overview}
              settings={settings}
              initialSubTab={initialRoutingSubTab}
              onSelectLog={setSelectedLog}
              onDataChanged={loadAll}
              notify={notify}
            />
          ) : null}

          {activeTab === "gateway" && gatewayInfo ? (
            <GatewayView
              data={gatewayInfo}
              providerSummaries={providerSummaries}
              onDataChanged={loadAll}
              notify={notify}
            />
          ) : null}

          {activeTab === "logs" ? (
            <LogsView
              refreshSignal={refreshTick}
              onSelectLog={setSelectedLog}
            />
          ) : null}

          <LogDetailDrawer
            log={selectedLog}
            onClose={() => setSelectedLog(null)}
          />
        </AppShell>
      )}

      <AnimatedToastStack
        toasts={toasts}
        onDismiss={dismissToast}
        onPause={pause}
        onResume={resume}
        fixed
        portal
        position="bottom-right"
        sound={false}
        labels={{
          dismiss: tr("关闭提示", "Dismiss toast"),
          region: tr("操作通知", "Notifications"),
          more: tr("另有 {count} 条通知", "{count} more"),
        }}
      />
    </MotionConfig>
  );
}
