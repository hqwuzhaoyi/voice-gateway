"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { LocaleProvider, type LocaleMessages } from "@/lib/i18n";

export type AppLocale = "zh" | "en";

const LOCALE_STORAGE_KEY = "vg_locale";

const BEUI_MESSAGES: Record<AppLocale, LocaleMessages> = {
  zh: {
    animatedSidebar: {
      label: "主侧边栏",
      toggle: "切换侧边栏",
      close: "关闭侧边栏",
    },
    themeToggle: {
      switchToLight: "切换浅色主题",
      switchToDark: "切换深色主题",
    },
    commandPalette: {
      placeholder: "搜索页面或快捷操作…",
      empty: "未找到匹配命令",
      close: "关闭命令面板",
      dialog: "命令面板",
      list: "可用命令",
      results: "结果",
      navigate: "选择",
      select: "执行",
      dismiss: "关闭",
      recent: "最近使用",
      clearRecent: "清空记录",
    },
    RefreshButton: {
      refresh: "刷新",
      refreshing: "刷新中",
      updated: "已同步",
    },
    CopyButton: {
      copy: "复制",
      copied: "已复制",
    },
    animatedToastStack: {
      dismiss: "关闭提示",
      region: "操作通知",
      more: "另有 {count} 条通知",
    },
    statusBar: {
      label: "状态历史",
      tableCaption: "{label} 数据",
      period: "时段",
      status: "状态",
      details: "详情",
      legend: "状态图例",
      inspect: "{label}: 查看时段",
      empty: "暂无状态数据",
      operational: "正常",
      degraded: "波动 / 回退",
      outage: "异常",
      maintenance: "维护中",
      unknown: "无流量",
    },
    xyChart: {
      noData: "暂无数据",
      missing: "无数据",
      dataCaption: "{label} 数据",
      category: "日期",
      total: "合计",
      series: "指标",
      seriesValue: "{name} {value}",
      totalValue: "合计 {value}",
    },
    barChart: {
      label: "柱状图",
      inspect: "{label}: 查看数据",
    },
    voiceNote: {
      record: "录音识别",
      send: "发送识别",
      discard: "取消录音",
      recording: "正在录音",
      sent: "已发送",
    },
    statefulButton: {
      loading: "处理中",
      success: "完成",
      error: "请重试",
    },
    avatarGroup: {
      label: "成员",
      showFewer: "收起成员",
      showMore: "展开其余 {count} 个",
    },
  },
  en: {
    animatedSidebar: {
      label: "Sidebar",
      toggle: "Toggle sidebar",
      close: "Close sidebar",
    },
    themeToggle: {
      switchToLight: "Switch to light mode",
      switchToDark: "Switch to dark mode",
    },
    commandPalette: {
      placeholder: "Search pages or quick actions…",
      empty: "No matching commands",
      close: "Close command palette",
      dialog: "Command palette",
      list: "Available commands",
      results: "Results",
      navigate: "Navigate",
      select: "Run",
      dismiss: "Close",
      recent: "Recent",
      clearRecent: "Clear recent",
    },
    RefreshButton: {
      refresh: "Refresh",
      refreshing: "Refreshing",
      updated: "Synced",
    },
    CopyButton: {
      copy: "Copy",
      copied: "Copied",
    },
    animatedToastStack: {
      dismiss: "Dismiss toast",
      region: "Notifications",
      more: "{count} more notifications",
    },
    statusBar: {
      label: "Service status",
      tableCaption: "{label} data",
      period: "Period",
      status: "Status",
      details: "Details",
      legend: "Status legend",
      inspect: "{label}: inspect period",
      empty: "No status data",
      operational: "Healthy",
      degraded: "Degraded",
      outage: "Error",
      maintenance: "Maintenance",
      unknown: "No traffic",
    },
    xyChart: {
      noData: "No data",
      missing: "no data",
      dataCaption: "{label} data",
      category: "Date",
      total: "Total",
      series: "Series",
      seriesValue: "{name} {value}",
      totalValue: "Total {value}",
    },
    barChart: {
      label: "Bar chart",
      inspect: "{label}: inspect categories",
    },
    voiceNote: {
      record: "Record",
      send: "Transcribe",
      discard: "Discard",
      recording: "Recording",
      sent: "Sent",
    },
    statefulButton: {
      loading: "Working",
      success: "Done",
      error: "Retry",
    },
    avatarGroup: {
      label: "Members",
      showFewer: "Show fewer",
      showMore: "Show {count} more",
    },
  },
};

interface AppI18nContextValue {
  lang: AppLocale;
  isZh: boolean;
  setLang: (next: AppLocale) => void;
  toggleLang: () => void;
  tr: (zh: string, en: string) => string;
}

const AppI18nContext = createContext<AppI18nContextValue>({
  lang: "zh",
  isZh: true,
  setLang: () => {},
  toggleLang: () => {},
  tr: (zh) => zh,
});

export function AppLocaleProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<AppLocale>("zh");

  useEffect(() => {
    try {
      const saved = localStorage.getItem(LOCALE_STORAGE_KEY);
      if (saved === "en" || saved === "zh") {
        setLangState(saved);
      }
    } catch {
      // ignore storage errors
    }
  }, []);

  useEffect(() => {
    if (typeof document === "undefined") return;
    document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    document.title =
      lang === "zh" ? "voice-gateway · 管理台" : "voice-gateway · Console";
  }, [lang]);

  const setLang = useCallback((next: AppLocale) => {
    setLangState(next);
    try {
      localStorage.setItem(LOCALE_STORAGE_KEY, next);
    } catch {
      // ignore storage errors
    }
  }, []);

  const toggleLang = useCallback(() => {
    setLangState((prev) => {
      const next: AppLocale = prev === "zh" ? "en" : "zh";
      try {
        localStorage.setItem(LOCALE_STORAGE_KEY, next);
      } catch {
        // ignore storage errors
      }
      return next;
    });
  }, []);

  const tr = useCallback(
    (zh: string, en: string) => (lang === "zh" ? zh : en),
    [lang],
  );

  const value = useMemo<AppI18nContextValue>(
    () => ({
      lang,
      isZh: lang === "zh",
      setLang,
      toggleLang,
      tr,
    }),
    [lang, setLang, toggleLang, tr],
  );

  return (
    <AppI18nContext.Provider value={value}>
      <LocaleProvider
        locale={lang === "zh" ? "zh-CN" : "en-US"}
        messages={BEUI_MESSAGES[lang]}
      >
        {children}
      </LocaleProvider>
    </AppI18nContext.Provider>
  );
}

export function useAppI18n(): AppI18nContextValue {
  return useContext(AppI18nContext);
}
