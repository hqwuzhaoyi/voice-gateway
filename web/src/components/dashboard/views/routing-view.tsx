"use client";

import {
  Activity,
  ArrowRight,
  ChevronDown,
  GitBranch,
  Layers,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { AnimatedBadge, type AnimatedBadgeStatus } from "@/components/motion/animated-badge";
import { AvatarGroup } from "@/components/motion/avatar-group";
import { Button } from "@/components/motion/button/base";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/motion/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleIndicator,
  CollapsibleTrigger,
} from "@/components/motion/collapsible";
import { Drawer } from "@/components/motion/drawer";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/motion/dropdown-menu";
import { Input } from "@/components/motion/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/motion/select";
import {
  SortableList,
  SortableListGroup,
  SortableListHandle,
  SortableListItem,
  SortableListItemContent,
  SortableListUndo,
} from "@/components/motion/sortable-stack";
import { Switch } from "@/components/motion/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/motion/tabs";
import { DigitSwap } from "@/components/motion/digit-swap";
import {
  api,
  type AdminSettings,
  type ChannelItem,
  type ModelAliasItem,
  type OverviewData,
  type ProviderSummaryItem,
  type RequestLogItem,
  type RouteGroupItem,
  type RouteGroupMember,
} from "@/lib/api";
import { cn } from "@/lib/utils";
import {
  GEMINI_FEMALE_VOICES,
  OPENAI_FEMALE_VOICES,
  PROVIDER_META,
  XIAOMI_MIMO_VOICES,
  type ProtocolKind,
  formatTs,
  formatUsd,
} from "../types";

export interface RoutingViewProps {
  routeGroups?: RouteGroupItem[];
  aliases: ModelAliasItem[];
  providerSummaries?: ProviderSummaryItem[];
  channels?: ChannelItem[];
  overview?: OverviewData | null;
  settings?: AdminSettings;
  initialSubTab?: "groups" | "live";
  onSelectLog?: (log: RequestLogItem) => void;
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

const CANONICAL_PROTOCOLS: ProtocolKind[] = [
  "gemini",
  "minimax",
  "openai",
  "xiaomi_mimo",
];

const STRATEGY_LABEL: Record<"priority" | "quota_first", string> = {
  priority: "按顺序",
  quota_first: "额度优先",
};

const STRATEGY_DESC: Record<"priority" | "quota_first", string> = {
  priority: "按顺序 (priority)",
  quota_first: "额度优先 (quota_first)",
};

type SortableDraftMember = RouteGroupMember & { id: ProtocolKind };

interface GroupDraft {
  slug: string;
  name: string;
  description: string;
  strategy: "priority" | "quota_first";
  fallback_enabled: boolean;
  enabled: boolean;
  is_default: boolean;
  members: SortableDraftMember[];
}

interface SelectOption {
  value: string;
  label: string;
  note?: string;
}

function getFallbackDefaults(
  proto: ProtocolKind,
  settings?: AdminSettings,
  summary?: ProviderSummaryItem,
): { tts: string; stt: string; voice: string } {
  const meta = PROVIDER_META[proto];
  if (summary) {
    return {
      tts: summary.tts_model || meta.defaultTts,
      stt: summary.stt_model || meta.defaultStt,
      voice: summary.default_voice || meta.defaultVoice,
    };
  }
  if (settings) {
    switch (proto) {
      case "gemini":
        return {
          tts: settings.gemini_tts_model || meta.defaultTts,
          stt: settings.gemini_stt_model || meta.defaultStt,
          voice: settings.gemini_default_voice || meta.defaultVoice,
        };
      case "openai":
        return {
          tts: settings.openai_tts_model || meta.defaultTts,
          stt: settings.openai_stt_model || meta.defaultStt,
          voice: settings.openai_default_voice || meta.defaultVoice,
        };
      case "minimax":
        return {
          tts: settings.minimax_tts_model || meta.defaultTts,
          stt: settings.minimax_stt_model || meta.defaultStt,
          voice: settings.minimax_default_voice || meta.defaultVoice,
        };
      case "xiaomi_mimo":
        return {
          tts: settings.xiaomi_mimo_tts_model || meta.defaultTts,
          stt: settings.xiaomi_mimo_stt_model || meta.defaultStt,
          voice: settings.xiaomi_mimo_default_voice || meta.defaultVoice,
        };
    }
  }
  return { tts: meta.defaultTts, stt: meta.defaultStt, voice: meta.defaultVoice };
}

function buildFallbackDefaultGroup(
  settings: AdminSettings | undefined,
  summaries: ProviderSummaryItem[],
): RouteGroupItem {
  const summaryMap = new Map(summaries.map((s) => [s.protocol, s]));
  const rawOrder = settings?.routing_order ?? CANONICAL_PROTOCOLS;
  const order: ProtocolKind[] = [];
  for (const p of rawOrder) {
    if (CANONICAL_PROTOCOLS.includes(p as ProtocolKind) && !order.includes(p as ProtocolKind)) {
      order.push(p as ProtocolKind);
    }
  }
  for (const p of CANONICAL_PROTOCOLS) {
    if (!order.includes(p)) order.push(p);
  }
  return {
    slug: "default",
    name: "默认路由组",
    description: "全局默认优先级链与各协议标准模型 / 音色配置",
    strategy: "priority",
    fallback_enabled: settings?.fallback_enabled ?? true,
    is_default: true,
    enabled: true,
    updated_at: 0,
    members: order.map((proto) => {
      const defs = getFallbackDefaults(proto, settings, summaryMap.get(proto));
      return {
        protocol: proto,
        tts_model: defs.tts,
        stt_model: defs.stt,
        voice: defs.voice,
        instructions: "",
        enabled: true,
      };
    }),
  };
}

function normalizeDraftMembers(
  existing: RouteGroupMember[],
  settings: AdminSettings | undefined,
  summaries: ProviderSummaryItem[],
  enableAllByDefault: boolean,
): SortableDraftMember[] {
  const summaryMap = new Map(summaries.map((s) => [s.protocol, s]));
  const existingMap = new Map(existing.map((m) => [m.protocol, m]));
  const orderedProtos: ProtocolKind[] = [];
  for (const m of existing) {
    if (CANONICAL_PROTOCOLS.includes(m.protocol) && !orderedProtos.includes(m.protocol)) {
      orderedProtos.push(m.protocol);
    }
  }
  for (const p of CANONICAL_PROTOCOLS) {
    if (!orderedProtos.includes(p)) orderedProtos.push(p);
  }
  return orderedProtos.map((proto) => {
    const found = existingMap.get(proto);
    const defs = getFallbackDefaults(proto, settings, summaryMap.get(proto));
    return {
      id: proto,
      protocol: proto,
      tts_model: found?.tts_model || defs.tts,
      stt_model: found?.stt_model || defs.stt,
      voice: found?.voice ?? (enableAllByDefault ? defs.voice : ""),
      instructions: found?.instructions ?? "",
      enabled: found ? found.enabled : enableAllByDefault,
    };
  });
}

function getProtocolModelOptions(
  proto: ProtocolKind,
  kind: "tts" | "stt",
  summary: ProviderSummaryItem | undefined,
  settings: AdminSettings | undefined,
): SelectOption[] {
  const fromSummary = (summary?.models ?? [])
    .filter((m) => m.kind === kind)
    .map((m) => ({
      value: m.id,
      label: m.id,
      note: m.note || (m.is_default ? "默认" : undefined),
    }));
  if (fromSummary.length > 0) return fromSummary;
  const defs = getFallbackDefaults(proto, settings, summary);
  const id = kind === "tts" ? defs.tts : defs.stt;
  return [{ value: id, label: id, note: "默认" }];
}

function getProtocolVoiceOptions(
  proto: ProtocolKind,
  summary: ProviderSummaryItem | undefined,
): SelectOption[] {
  if (summary && summary.voices.length > 0) {
    return summary.voices.map((v) => ({
      value: v.id,
      label: v.label && v.label !== v.id ? `${v.id} · ${v.label}` : v.id,
      note: v.note,
    }));
  }
  if (proto === "gemini") {
    return GEMINI_FEMALE_VOICES.map((v) => ({ value: v.value, label: v.value, note: v.note }));
  }
  if (proto === "openai") {
    return OPENAI_FEMALE_VOICES.map((v) => ({ value: v.value, label: v.value, note: v.note }));
  }
  if (proto === "xiaomi_mimo") {
    return XIAOMI_MIMO_VOICES.map((v) => ({ value: v.value, label: v.value, note: v.note }));
  }
  return [
    { value: "female-shaonv", label: "female-shaonv", note: "少女女声" },
    { value: "female-yujie", label: "female-yujie", note: "御姐女声" },
    { value: "female-chengshu", label: "female-chengshu", note: "成熟女声" },
    { value: "female-tianmei", label: "female-tianmei", note: "甜美女声" },
  ];
}

function getLogStatusInfo(log: RequestLogItem): {
  label: string;
  status: AnimatedBadgeStatus;
} {
  if (log.status_code >= 400) {
    return { label: `失败 ${log.status_code}`, status: "danger" };
  }
  if (log.fallback_used) {
    return { label: "改道回退", status: "warning" };
  }
  if (log.rate_limited) {
    return { label: "429 后成功", status: "warning" };
  }
  return {
    label: log.status_code === 101 ? "101 WS" : "正常",
    status: "success",
  };
}

interface OptionOrCustomFieldProps {
  label: string;
  value: string;
  options: SelectOption[];
  placeholder?: string;
  allowEmptyDefault?: boolean;
  emptyLabel?: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onChange: (value: string) => void;
}

function OptionOrCustomField({
  label,
  value,
  options,
  placeholder,
  allowEmptyDefault = false,
  emptyLabel = "跟随协议默认",
  open,
  onOpenChange,
  onChange,
}: OptionOrCustomFieldProps) {
  const [customMode, setCustomMode] = useState(false);
  const EMPTY_SENTINEL = "__protocol_default__";

  const mergedOptions = useMemo(() => {
    const list = [...options];
    if (value && !list.some((o) => o.value === value)) {
      list.unshift({ value, label: value, note: "当前配置" });
    }
    return list;
  }, [options, value]);

  const selectValue = value ? value : allowEmptyDefault ? EMPTY_SENTINEL : mergedOptions[0]?.value ?? "";

  return (
    <div className={cn("space-y-1 relative", open && "z-30")}>
      <div className="flex items-center justify-between gap-1">
        <span className="text-[11px] font-medium text-muted-foreground">{label}</span>
        <button
          type="button"
          onClick={() => setCustomMode((v) => !v)}
          className="text-[10px] text-muted-foreground hover:text-foreground transition-colors"
        >
          {customMode ? "从列表选择" : "自定义"}
        </button>
      </div>
      {customMode ? (
        <Input
          value={value}
          onChange={onChange}
          placeholder={placeholder ?? label}
          classNames={{
            field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
            input: "text-xs mono",
          }}
        />
      ) : (
        <Select
          value={selectValue}
          open={open}
          onOpenChange={onOpenChange}
          onValueChange={(next) => onChange(next === EMPTY_SENTINEL ? "" : next)}
          sound={false}
        >
          <SelectTrigger className="h-8 rounded-[7px] px-2.5 text-xs bg-background">
            <SelectValue placeholder={placeholder ?? "选择…"} />
          </SelectTrigger>
          <SelectContent className="max-h-60 overflow-y-auto">
            {allowEmptyDefault ? (
              <SelectItem value={EMPTY_SENTINEL} className="text-xs">
                <span>{emptyLabel}</span>
              </SelectItem>
            ) : null}
            {mergedOptions.map((opt) => (
              <SelectItem key={opt.value} value={opt.value} className="text-xs">
                <span className="mono">{opt.label}</span>
                {opt.note ? (
                  <span className="text-[11px] text-muted-foreground ml-1.5">{opt.note}</span>
                ) : null}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
    </div>
  );
}

export function RoutingView({
  routeGroups: routeGroupsProp,
  aliases,
  providerSummaries: providerSummariesProp,
  channels: channelsProp,
  overview: overviewProp,
  settings,
  initialSubTab = "groups",
  onSelectLog,
  onDataChanged,
  notify,
}: RoutingViewProps) {
  const [subTab, setSubTab] = useState<"groups" | "live">(initialSubTab);

  // Graceful standalone state when optional props aren't passed yet
  const [localGroups, setLocalGroups] = useState<RouteGroupItem[]>([]);
  const [localSummaries, setLocalSummaries] = useState<ProviderSummaryItem[]>([]);
  const [localChannels, setLocalChannels] = useState<ChannelItem[]>([]);
  const [localOverview, setLocalOverview] = useState<OverviewData | null>(null);

  const needsLocalGroups = routeGroupsProp === undefined;
  const needsLocalSummaries = providerSummariesProp === undefined;
  const needsLocalChannels = channelsProp === undefined;
  const needsLocalOverview = overviewProp === undefined;

  const refreshStandaloneFallbacks = useCallback(async () => {
    try {
      const tasks: Promise<void>[] = [];
      if (needsLocalGroups) {
        tasks.push(api.listRouteGroups().then((r) => setLocalGroups(r.groups)));
      }
      if (needsLocalSummaries) {
        tasks.push(api.providersSummary().then((r) => setLocalSummaries(r.providers)));
      }
      if (needsLocalChannels) {
        tasks.push(api.listChannels().then((r) => setLocalChannels(r.channels)));
      }
      if (needsLocalOverview) {
        tasks.push(api.overview().then((r) => setLocalOverview(r)));
      }
      if (tasks.length > 0) await Promise.all(tasks);
    } catch {
      // ignore fallback fetch error; parent handles auth/errors
    }
  }, [needsLocalGroups, needsLocalSummaries, needsLocalChannels, needsLocalOverview]);

  useEffect(() => {
    setSubTab(initialSubTab);
  }, [initialSubTab]);

  useEffect(() => {
    void refreshStandaloneFallbacks();
  }, [refreshStandaloneFallbacks]);

  const providerSummaries = providerSummariesProp ?? localSummaries;
  const channels = channelsProp ?? localChannels;
  const overview = overviewProp ?? localOverview;

  const summaryMap = useMemo(
    () => new Map(providerSummaries.map((s) => [s.protocol, s])),
    [providerSummaries],
  );

  const routeGroups = useMemo(() => {
    const raw = routeGroupsProp ?? localGroups;
    const list = [...raw];
    if (!list.some((g) => g.is_default || g.slug === "default")) {
      list.unshift(buildFallbackDefaultGroup(settings, providerSummaries));
    }
    return list.sort((a, b) => {
      if (a.is_default !== b.is_default) return a.is_default ? -1 : 1;
      return a.slug.localeCompare(b.slug);
    });
  }, [routeGroupsProp, localGroups, settings, providerSummaries]);

  // Groups toolbar filters
  const [groupQuery, setGroupQuery] = useState("");
  const [strategyFilter, setStrategyFilter] = useState<"all" | "priority" | "quota_first">("all");
  const [savingGroupSlug, setSavingGroupSlug] = useState<string | null>(null);

  const filteredGroups = useMemo(() => {
    const q = groupQuery.trim().toLowerCase();
    return routeGroups.filter((g) => {
      if (strategyFilter !== "all" && g.strategy !== strategyFilter) return false;
      if (!q) return true;
      if (
        g.slug.toLowerCase().includes(q) ||
        g.name.toLowerCase().includes(q) ||
        g.description.toLowerCase().includes(q)
      ) {
        return true;
      }
      return g.members.some(
        (m) =>
          m.protocol.toLowerCase().includes(q) ||
          PROVIDER_META[m.protocol]?.label.toLowerCase().includes(q) ||
          m.tts_model.toLowerCase().includes(q) ||
          m.stt_model.toLowerCase().includes(q) ||
          m.voice.toLowerCase().includes(q),
      );
    });
  }, [routeGroups, groupQuery, strategyFilter]);

  const enabledGroupCount = useMemo(
    () => routeGroups.filter((g) => g.enabled).length,
    [routeGroups],
  );

  // Drawer state for create/edit Route Group
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [drawerMode, setDrawerMode] = useState<"create" | "edit">("edit");
  const [draft, setDraft] = useState<GroupDraft | null>(null);
  const [groupSaveState, setGroupSaveState] = useState<ButtonState>("idle");
  const [confirmDeleteSlug, setConfirmDeleteSlug] = useState<string | null>(null);
  const [deletingGroup, setDeletingGroup] = useState(false);
  const [openSelectKey, setOpenSelectKey] = useState<string | null>(null);

  // Model Aliases CRUD state
  const [aliasName, setAliasName] = useState("");
  const [aliasProtocol, setAliasProtocol] = useState<ProtocolKind>("xiaomi_mimo");
  const [aliasTargetModel, setAliasTargetModel] = useState("mimo-v2.5-tts");
  const [aliasTargetVoice, setAliasTargetVoice] = useState("");
  const [aliasSaveState, setAliasSaveState] = useState<ButtonState>("idle");

  // Live routing tab state
  const [liveLogs, setLiveLogs] = useState<RequestLogItem[]>([]);
  const [liveLogsLoading, setLiveLogsLoading] = useState(false);
  const [liveFilter, setLiveFilter] = useState<"all" | "fallback" | "error">("all");

  const fetchLiveLogs = useCallback(async () => {
    setLiveLogsLoading(true);
    try {
      const res = await api.logs({ limit: 30, offset: 0 });
      setLiveLogs(res.items);
    } catch {
      // keep overview.recent_logs fallback
    } finally {
      setLiveLogsLoading(false);
    }
  }, []);

  useEffect(() => {
    if (subTab === "live") {
      void fetchLiveLogs();
    }
  }, [subTab, fetchLiveLogs]);

  const displayedLiveLogs = useMemo(() => {
    const base = liveLogs.length > 0 ? liveLogs : (overview?.recent_logs ?? []);
    return base.filter((log) => {
      if (liveFilter === "fallback") return log.fallback_used;
      if (liveFilter === "error") return log.status_code >= 400;
      return true;
    });
  }, [liveLogs, overview?.recent_logs, liveFilter]);

  const defaultGroup = useMemo(
    () => routeGroups.find((g) => g.is_default || g.slug === "default") ?? routeGroups[0],
    [routeGroups],
  );

  const openCreateDrawer = () => {
    setDrawerMode("create");
    setConfirmDeleteSlug(null);
    setOpenSelectKey(null);
    setGroupSaveState("idle");
    setDraft({
      slug: "",
      name: "",
      description: "",
      strategy: "priority",
      fallback_enabled: true,
      enabled: true,
      is_default: false,
      members: normalizeDraftMembers([], settings, providerSummaries, true),
    });
    setDrawerOpen(true);
  };

  const openEditDrawer = (group: RouteGroupItem) => {
    setDrawerMode("edit");
    setConfirmDeleteSlug(null);
    setOpenSelectKey(null);
    setGroupSaveState("idle");
    setDraft({
      slug: group.slug,
      name: group.name,
      description: group.description,
      strategy: group.strategy,
      fallback_enabled: group.fallback_enabled,
      enabled: group.enabled,
      is_default: group.is_default,
      members: normalizeDraftMembers(
        group.members,
        settings,
        providerSummaries,
        group.is_default,
      ),
    });
    setDrawerOpen(true);
  };

  const mutateAndSync = async () => {
    await Promise.all([onDataChanged(), refreshStandaloneFallbacks()]);
  };

  const handleQuickStrategyChange = async (
    group: RouteGroupItem,
    nextStrategy: "priority" | "quota_first",
  ) => {
    if (group.strategy === nextStrategy) return;
    setSavingGroupSlug(group.slug);
    try {
      await api.upsertRouteGroup({
        slug: group.slug,
        name: group.name,
        description: group.description,
        strategy: nextStrategy,
        fallback_enabled: group.fallback_enabled,
        members: group.members,
        enabled: group.enabled,
      });
      notify("success", `「${group.name}」调度策略已更新`, STRATEGY_DESC[nextStrategy]);
      await mutateAndSync();
    } catch (err) {
      notify("error", "策略更新失败", err instanceof Error ? err.message : undefined);
    } finally {
      setSavingGroupSlug(null);
    }
  };

  const handleQuickToggleGroup = async (group: RouteGroupItem, nextEnabled: boolean) => {
    if (group.is_default) return;
    setSavingGroupSlug(group.slug);
    try {
      await api.upsertRouteGroup({
        slug: group.slug,
        name: group.name,
        description: group.description,
        strategy: group.strategy,
        fallback_enabled: group.fallback_enabled,
        members: group.members,
        enabled: nextEnabled,
      });
      notify(
        "success",
        nextEnabled ? `已启用路由组「${group.name}」` : `已停用路由组「${group.name}」`,
      );
      await mutateAndSync();
    } catch (err) {
      notify("error", "切换状态失败", err instanceof Error ? err.message : undefined);
    } finally {
      setSavingGroupSlug(null);
    }
  };

  const handleSaveGroup = async (e: FormEvent) => {
    e.preventDefault();
    if (!draft) return;

    const cleanSlug = draft.is_default ? "default" : draft.slug.trim();
    const cleanName = draft.name.trim() || (draft.is_default ? "默认路由组" : "");
    if (!cleanSlug) {
      notify("error", "请填写路由组标识 (slug)", "例如：group/cn-fast 或 tts-lowcost");
      return;
    }
    if (!cleanName) {
      notify("error", "请填写路由组名称");
      return;
    }
    const enabledCount = draft.members.filter((m) => m.enabled).length;
    if (enabledCount === 0) {
      notify("error", "请至少启用一个成员供应商");
      return;
    }

    setGroupSaveState("loading");
    try {
      const payloadMembers: RouteGroupMember[] = draft.members.map((m) => ({
        protocol: m.protocol,
        tts_model: m.tts_model.trim(),
        stt_model: m.stt_model.trim(),
        voice: m.voice.trim(),
        instructions: m.instructions.trim(),
        enabled: m.enabled,
      }));
      await api.upsertRouteGroup({
        slug: cleanSlug,
        name: cleanName,
        description: draft.description.trim(),
        strategy: draft.strategy,
        fallback_enabled: draft.fallback_enabled,
        members: payloadMembers,
        enabled: draft.is_default ? true : draft.enabled,
      });
      setGroupSaveState("success");
      notify(
        "success",
        draft.is_default ? "默认路由组与全局默认参数已热更新" : `路由组「${cleanName}」已保存`,
      );
      await mutateAndSync();
      setTimeout(() => {
        setDrawerOpen(false);
        setGroupSaveState("idle");
      }, 350);
    } catch (err) {
      setGroupSaveState("error");
      notify("error", "保存路由组失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setGroupSaveState("idle"), 1500);
    }
  };

  const handleDeleteGroup = async (slug: string) => {
    setDeletingGroup(true);
    try {
      await api.deleteRouteGroup(slug);
      notify("success", `已删除路由组「${slug}」`);
      setDrawerOpen(false);
      setConfirmDeleteSlug(null);
      await mutateAndSync();
    } catch (err) {
      notify("error", "删除路由组失败", err instanceof Error ? err.message : undefined);
    } finally {
      setDeletingGroup(false);
    }
  };

  const updateDraftMember = (
    proto: ProtocolKind,
    patch: Partial<SortableDraftMember>,
  ) => {
    setDraft((prev) =>
      prev
        ? {
            ...prev,
            members: prev.members.map((m) => (m.protocol === proto ? { ...m, ...patch } : m)),
          }
        : prev,
    );
  };

  // Model Aliases handlers
  const handleAliasProtocolChange = (nextStr: string) => {
    const nextProto = nextStr as ProtocolKind;
    setAliasProtocol(nextProto);
    const defs = getFallbackDefaults(nextProto, settings, summaryMap.get(nextProto));
    setAliasTargetModel(defs.tts);
  };

  const handleUpsertAlias = async (e: FormEvent) => {
    e.preventDefault();
    if (!aliasName.trim() || !aliasTargetModel.trim()) {
      notify("error", "请填写客户端别名与目标上游模型");
      return;
    }
    setAliasSaveState("loading");
    try {
      await api.upsertAlias({
        alias: aliasName.trim(),
        target_protocol: aliasProtocol,
        target_model: aliasTargetModel.trim(),
        target_voice: aliasTargetVoice.trim() || undefined,
        enabled: true,
      });
      setAliasName("");
      setAliasTargetVoice("");
      setAliasSaveState("success");
      notify("success", "模型别名映射已保存");
      await mutateAndSync();
      setTimeout(() => setAliasSaveState("idle"), 1200);
    } catch (err) {
      setAliasSaveState("error");
      notify("error", "保存别名失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setAliasSaveState("idle"), 1500);
    }
  };

  const handleDeleteAlias = async (alias: string) => {
    try {
      await api.deleteAlias(alias);
      notify("success", `已删除别名「${alias}」`);
      await mutateAndSync();
    } catch (err) {
      notify("error", "删除别名失败", err instanceof Error ? err.message : undefined);
    }
  };

  const defaultChainMembers = useMemo(
    () => (defaultGroup?.members ?? []).filter((m) => m.enabled),
    [defaultGroup],
  );

  return (
    <div className="space-y-4">
      <Tabs
        value={subTab}
        onValueChange={(v) => setSubTab(v as "groups" | "live")}
        variant="segment"
        sound={false}
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <TabsList className="border border-border bg-card">
            <TabsTrigger value="groups" icon={<Layers className="h-3.5 w-3.5" />}>
              路由组 Groups
            </TabsTrigger>
            <TabsTrigger value="live" icon={<Activity className="h-3.5 w-3.5" />}>
              实时决策 Live
            </TabsTrigger>
          </TabsList>

          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <span className="hidden sm:inline">默认链</span>
            <div className="inline-flex items-center gap-1 rounded-[8px] border border-border bg-card px-2 py-1">
              {defaultChainMembers.map((m, idx) => (
                <span key={m.protocol} className="inline-flex items-center gap-1">
                  {idx > 0 ? <ArrowRight className="h-3 w-3 text-muted-foreground/60" /> : null}
                  <span className="mono text-[11px] font-medium text-foreground">
                    {PROVIDER_META[m.protocol]?.short ?? m.protocol}
                  </span>
                </span>
              ))}
            </div>
          </div>
        </div>

        {/* Tab 1: Route Groups & Model Aliases */}
        <TabsContent value="groups" className="mt-4 space-y-4">
          {/* Header Toolbar */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-[12px] border border-border bg-card px-3.5 py-2.5">
            <div className="flex flex-wrap items-center gap-2 flex-1 min-w-[220px]">
              <Input
                value={groupQuery}
                onChange={setGroupQuery}
                placeholder="筛选路由组与模型…"
                leftIcon={<Search className="h-3.5 w-3.5" />}
                className="w-full sm:w-64"
                classNames={{
                  field: "h-8 rounded-[8px] px-2.5 border-border bg-background",
                  input: "text-xs",
                }}
              />
              <Select
                value={strategyFilter}
                onValueChange={(v) =>
                  setStrategyFilter(v as "all" | "priority" | "quota_first")
                }
                sound={false}
              >
                <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs bg-background min-w-[120px]">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all" className="text-xs">
                    全部策略
                  </SelectItem>
                  <SelectItem value="priority" className="text-xs">
                    按顺序 (priority)
                  </SelectItem>
                  <SelectItem value="quota_first" className="text-xs">
                    额度优先 (quota_first)
                  </SelectItem>
                </SelectContent>
              </Select>
              <span className="text-xs text-muted-foreground tabular px-1">
                {routeGroups.length} 个路由组 · {enabledGroupCount} 个已启用
              </span>
            </div>

            <Button
              type="button"
              size="sm"
              sound={false}
              onClick={openCreateDrawer}
              className="h-8 rounded-[8px] px-3 text-xs font-medium shrink-0"
            >
              <Plus className="h-3.5 w-3.5" />
              新建路由组
            </Button>
          </div>

          {/* Route Group Cards List */}
          {filteredGroups.length === 0 ? (
            <div className="rounded-[12px] border border-dashed border-border bg-card py-10 text-center text-xs text-muted-foreground">
              未找到匹配的路由组，可清空筛选条件或点击右上角「新建路由组」
            </div>
          ) : (
            <div className="space-y-2.5">
              {filteredGroups.map((group) => {
                const enabledMembers = group.members.filter((m) => m.enabled);
                const PROTOCOL_GLYPH: Record<ProtocolKind, string> = {
                  gemini: "G",
                  minimax: "M",
                  openai: "O",
                  xiaomi_mimo: "米",
                };
                const avatarMembers = enabledMembers.map((m) => ({
                  id: m.protocol,
                  name: PROVIDER_META[m.protocol]?.label ?? m.protocol,
                  short: PROTOCOL_GLYPH[m.protocol] ?? "?",
                }));

                return (
                  <Card
                    key={group.slug}
                    size="compact"
                    className={cn(
                      "rounded-[12px] border-border bg-card gap-3 py-3.5",
                      !group.enabled && "opacity-70",
                    )}
                  >
                    <CardHeader className="flex flex-col gap-2 md:grid md:gap-1">
                      <div className="flex flex-wrap items-center gap-2 min-w-0">
                        {avatarMembers.length > 0 ? (
                          <AvatarGroup
                            size="sm"
                            max={4}
                            label={`${group.name} 成员供应商`}
                            members={avatarMembers}
                          />
                        ) : null}
                        <CardTitle className="text-sm font-semibold truncate">
                          {group.name}
                        </CardTitle>
                        <span className="mono text-[11px] px-1.5 py-0.5 rounded-[6px] border border-border bg-background text-muted-foreground">
                          {group.slug}
                        </span>
                        {group.is_default ? (
                          <AnimatedBadge status="info" size="sm" showIcon={false}>
                            默认
                          </AnimatedBadge>
                        ) : null}
                        <div className="hidden md:inline-flex items-center gap-1 ml-0.5">
                          {enabledMembers.map((m, idx) => (
                            <span
                              key={m.protocol}
                              className="inline-flex items-center gap-1"
                            >
                              {idx > 0 ? (
                                <span className="text-[10px] text-muted-foreground/60">→</span>
                              ) : null}
                              <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-foreground">
                                {PROVIDER_META[m.protocol]?.short ?? m.protocol}
                              </span>
                            </span>
                          ))}
                        </div>
                      </div>
                      <CardDescription className="text-xs leading-normal">
                        {group.description ||
                          (group.is_default
                            ? "客户端传标准 tts-1 / whisper-1 时命中此默认链；编辑此处即直接修改全局协议默认参数与回退"
                            : `客户端传 model="${group.slug}" 或 "${group.slug.startsWith("group/") ? group.slug.slice(6) : `group/${group.slug}`}" 时命中此路由组`)}
                      </CardDescription>

                      <CardAction className="flex-wrap gap-1.5 self-start md:justify-self-end">
                        <DropdownMenu sound={false}>
                          <DropdownMenuTrigger disabled={savingGroupSlug === group.slug}>
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              sound={false}
                              disabled={savingGroupSlug === group.slug}
                              className="h-7 rounded-[7px] px-2.5 text-xs gap-1 bg-background"
                            >
                              <span>{STRATEGY_LABEL[group.strategy]}</span>
                              <ChevronDown className="h-3 w-3 opacity-60" />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end" className="min-w-[180px]">
                            <DropdownMenuRadioGroup
                              value={group.strategy}
                              onValueChange={(next) =>
                                void handleQuickStrategyChange(
                                  group,
                                  next as "priority" | "quota_first",
                                )
                              }
                            >
                              <DropdownMenuRadioItem
                                value="priority"
                                closeOnSelect
                                className="text-xs"
                              >
                                按顺序 (priority)
                              </DropdownMenuRadioItem>
                              <DropdownMenuRadioItem
                                value="quota_first"
                                closeOnSelect
                                className="text-xs"
                              >
                                额度优先 (quota_first)
                              </DropdownMenuRadioItem>
                            </DropdownMenuRadioGroup>
                          </DropdownMenuContent>
                        </DropdownMenu>

                        <span
                          className={cn(
                            "inline-flex items-center h-7 px-2 rounded-[7px] border text-[11px] font-medium",
                            group.fallback_enabled
                              ? "border-[var(--status-ok-bd)] bg-[var(--status-ok-bg)] text-[var(--status-ok-fg)]"
                              : "border-border bg-muted text-muted-foreground",
                          )}
                        >
                          {group.fallback_enabled ? "自动回退" : "不回退"}
                        </span>

                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          sound={false}
                          onClick={() => openEditDrawer(group)}
                          className="h-7 rounded-[7px] px-2.5 text-xs gap-1 bg-background"
                        >
                          <Pencil className="h-3 w-3" />
                          编辑
                        </Button>

                        <Switch
                          sound={false}
                          checked={group.enabled}
                          disabled={group.is_default || savingGroupSlug === group.slug}
                          ariaLabel={`切换路由组 ${group.name} 启用状态`}
                          onCheckedChange={(checked) =>
                            void handleQuickToggleGroup(group, checked)
                          }
                          className="scale-90 origin-right"
                        />
                      </CardAction>
                    </CardHeader>

                    <CardContent>
                      {enabledMembers.length === 0 ? (
                        <div className="rounded-[8px] border border-dashed border-border bg-background px-3 py-2.5 text-xs text-muted-foreground">
                          该路由组尚未启用任何成员供应商，请点击「编辑」开启成员
                        </div>
                      ) : (
                        <div className="divide-y divide-border rounded-[9px] border border-border bg-background">
                          {enabledMembers.map((member, idx) => {
                            const summary = summaryMap.get(member.protocol);
                            const meta = PROVIDER_META[member.protocol];
                            const spent = summary?.spent_usd ?? 0;
                            const limit = summary?.limit_usd ?? 0;
                            const remaining = summary?.remaining_usd ?? 0;
                            const usedRatio =
                              limit > 0 ? Math.min(100, Math.max(0, (spent / limit) * 100)) : 0;
                            const activeCh = summary?.active_channels ?? 0;
                            const totalCh = summary?.total_channels ?? 0;
                            const ttsVal =
                              member.tts_model || summary?.tts_model || meta.defaultTts;
                            const sttVal =
                              member.stt_model || summary?.stt_model || meta.defaultStt;
                            const voiceVal = member.voice || "默认";

                            return (
                              <div
                                key={member.protocol}
                                className="flex flex-col md:flex-row md:items-center justify-between gap-2 px-3 py-2 text-xs"
                              >
                                <div className="flex flex-wrap items-center gap-2 min-w-0">
                                  <span className="mono text-[11px] w-5 text-muted-foreground tabular">
                                    #{idx + 1}
                                  </span>
                                  <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-foreground font-medium">
                                    {meta.short}
                                  </span>
                                  <span className="font-medium text-foreground whitespace-nowrap">
                                    {summary?.label ?? meta.label}
                                  </span>
                                  {summary ? (
                                    <span
                                      className={cn(
                                        "inline-flex items-center gap-1 text-[11px] tabular",
                                        activeCh > 0
                                          ? "text-muted-foreground"
                                          : "text-[var(--status-warn-fg)]",
                                      )}
                                    >
                                      <span
                                        className={cn(
                                          "h-1.5 w-1.5 rounded-full",
                                          activeCh > 0
                                            ? "bg-[var(--status-ok-fg)]"
                                            : "bg-[var(--status-warn-fg)]",
                                        )}
                                      />
                                      {activeCh}/{totalCh} 通道
                                    </span>
                                  ) : null}
                                  <div className="flex flex-wrap items-center gap-1">
                                    <span className="mono text-[11px] px-1.5 py-0.5 rounded-[5px] border border-border bg-card text-foreground">
                                      TTS {ttsVal}
                                    </span>
                                    <span className="mono text-[11px] px-1.5 py-0.5 rounded-[5px] border border-border bg-card text-muted-foreground">
                                      STT {sttVal}
                                    </span>
                                    <span className="mono text-[11px] px-1.5 py-0.5 rounded-[5px] border border-border bg-card text-muted-foreground">
                                      音色 {voiceVal}
                                    </span>
                                  </div>
                                </div>

                                <div className="flex items-center gap-2.5 shrink-0 md:min-w-[230px] md:justify-end">
                                  {summary ? (
                                    <>
                                      <div className="w-24 h-1.5 rounded-full bg-muted overflow-hidden">
                                        <div
                                          className={cn(
                                            "h-full rounded-full transition-all",
                                            limit > 0 && usedRatio >= 90
                                              ? "bg-[var(--status-err-fg)]"
                                              : limit > 0 && usedRatio >= 75
                                                ? "bg-[var(--status-warn-fg)]"
                                                : "bg-foreground/75",
                                          )}
                                          style={{
                                            width: `${limit > 0 ? usedRatio : spent > 0 ? 18 : 0}%`,
                                          }}
                                        />
                                      </div>
                                      <span className="mono text-[11px] text-muted-foreground tabular whitespace-nowrap">
                                        {limit > 0
                                          ? `剩余 ${formatUsd(remaining)} / ${formatUsd(limit)}`
                                          : `已用 ${formatUsd(spent)} · 不封顶`}
                                      </span>
                                    </>
                                  ) : (
                                    <span className="text-[11px] text-muted-foreground">
                                      等待额度数据…
                                    </span>
                                  )}
                                </div>
                              </div>
                            );
                          })}
                        </div>
                      )}
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}

          {/* Model Aliases Collapsible Card */}
          <Collapsible
            defaultOpen
            className="rounded-[12px] border border-border bg-card"
          >
            <CollapsibleTrigger className="px-4 py-3 rounded-[12px] hover:bg-muted/40">
              <div className="flex items-center gap-2 min-w-0">
                <GitBranch className="h-4 w-4 text-muted-foreground shrink-0" />
                <div className="text-left min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-semibold text-foreground">
                      模型别名映射 (Model Aliases)
                    </span>
                    <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground tabular">
                      {aliases.length}
                    </span>
                  </div>
                  <p className="text-xs text-muted-foreground font-normal truncate">
                    将客户端传入的自定义模型名精确映射到任意上游协议、模型与音色
                  </p>
                </div>
              </div>
              <CollapsibleIndicator />
            </CollapsibleTrigger>

            <CollapsibleContent contentClassName="px-4 pb-4 pt-1 space-y-3">
              {aliases.length === 0 ? (
                <div className="rounded-[8px] border border-dashed border-border bg-background py-3 text-center text-xs text-muted-foreground">
                  暂无别名规则，例如可将 <code className="mono">tts-hd-cn</code> 映射到 MiMo
                </div>
              ) : (
                <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
                  {aliases.map((a) => (
                    <div
                      key={a.alias}
                      className="flex items-center justify-between gap-2 rounded-[8px] border border-border bg-background px-3 py-2 text-xs"
                    >
                      <div className="min-w-0 flex items-center gap-1.5 flex-wrap">
                        <span className="mono font-medium text-foreground">{a.alias}</span>
                        <span className="text-muted-foreground">→</span>
                        <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-foreground">
                          {PROVIDER_META[a.target_protocol]?.short ?? a.target_protocol}
                        </span>
                        <span className="mono text-muted-foreground truncate">
                          {a.target_model}
                          {a.target_voice ? ` · ${a.target_voice}` : ""}
                        </span>
                      </div>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        sound={false}
                        aria-label={`删除别名 ${a.alias}`}
                        onClick={() => void handleDeleteAlias(a.alias)}
                        className="h-7 w-7 rounded-[6px] text-muted-foreground hover:text-destructive shrink-0"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}

              <form
                onSubmit={handleUpsertAlias}
                className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-2 pt-2 border-t border-border items-end"
              >
                <Input
                  label="客户端模型名"
                  placeholder="tts-hd-cn"
                  value={aliasName}
                  onChange={setAliasName}
                  classNames={{
                    label: "text-[11px] text-muted-foreground mb-1",
                    field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <div className="space-y-1">
                  <span className="block text-[11px] text-muted-foreground">目标协议</span>
                  <Select
                    value={aliasProtocol}
                    onValueChange={handleAliasProtocolChange}
                    sound={false}
                  >
                    <SelectTrigger className="h-8 rounded-[7px] px-2.5 text-xs bg-background">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {CANONICAL_PROTOCOLS.map((p) => (
                        <SelectItem key={p} value={p} className="text-xs">
                          {PROVIDER_META[p].label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                <Input
                  label="上游模型"
                  placeholder="mimo-v2.5-tts"
                  value={aliasTargetModel}
                  onChange={setAliasTargetModel}
                  classNames={{
                    label: "text-[11px] text-muted-foreground mb-1",
                    field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label="默认音色（可选）"
                  placeholder="冰糖 / coral"
                  value={aliasTargetVoice}
                  onChange={setAliasTargetVoice}
                  classNames={{
                    label: "text-[11px] text-muted-foreground mb-1",
                    field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <StatefulButton
                  type="submit"
                  variant="outline"
                  size="sm"
                  state={aliasSaveState}
                  sound={false}
                  icon={<Plus className="h-3.5 w-3.5" />}
                  loadingText="保存中…"
                  successText="已添加"
                  errorText="失败"
                  className="h-8 rounded-[8px] text-xs w-full"
                >
                  添加 / 更新别名
                </StatefulButton>
              </form>
            </CollapsibleContent>
          </Collapsible>
        </TabsContent>

        {/* Tab 2: Live Routing */}
        <TabsContent value="live" className="mt-4 space-y-4">
          {/* Top Gateway Routing Strip */}
          <div className="flex flex-wrap items-center justify-between gap-4 rounded-[12px] border border-border bg-card px-4 py-3.5">
            <div className="space-y-1.5 min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-sm font-semibold text-foreground">
                  voice-gateway 路由器
                </span>
                <div className="inline-flex items-center gap-1 rounded-[7px] border border-border bg-background px-2 py-0.5">
                  {defaultChainMembers.map((m, idx) => (
                    <span key={m.protocol} className="inline-flex items-center gap-1">
                      {idx > 0 ? (
                        <span className="text-[10px] text-muted-foreground">→</span>
                      ) : null}
                      <span className="mono text-[11px] font-medium text-foreground">
                        {PROVIDER_META[m.protocol]?.short ?? m.protocol}
                      </span>
                    </span>
                  ))}
                </div>
                <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
                  {defaultGroup ? STRATEGY_LABEL[defaultGroup.strategy] : "按顺序"}
                </span>
                <span
                  className={cn(
                    "text-[11px] px-1.5 py-0.5 rounded border",
                    (defaultGroup?.fallback_enabled ?? settings?.fallback_enabled ?? true)
                      ? "border-[var(--status-ok-bd)] bg-[var(--status-ok-bg)] text-[var(--status-ok-fg)]"
                      : "border-border bg-muted text-muted-foreground",
                  )}
                >
                  {(defaultGroup?.fallback_enabled ?? settings?.fallback_enabled ?? true)
                    ? "自动回退开启"
                    : "回退已关闭"}
                </span>
              </div>

              <div className="flex items-center gap-2 text-xs text-muted-foreground">
                <span className="relative flex h-2 w-2">
                  <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-[var(--status-ok-fg)] opacity-60" />
                  <span className="relative inline-flex rounded-full h-2 w-2 bg-[var(--status-ok-fg)]" />
                </span>
                <span>实时 · 最近路由与改道决策</span>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-4">
              <div className="flex items-center gap-4 border-r border-border pr-4">
                <div>
                  <div className="text-[11px] text-muted-foreground">24h 请求</div>
                  <div className="text-base font-semibold mono tabular text-foreground">
                    <DigitSwap value={overview?.calls_24h ?? 0} />
                    <span className="text-xs font-normal text-muted-foreground ml-1">请求</span>
                  </div>
                </div>
                <div>
                  <div className="text-[11px] text-muted-foreground">24h 改道</div>
                  <div className="text-base font-semibold mono tabular text-[var(--status-warn-fg)]">
                    <DigitSwap value={overview?.fallback_24h ?? 0} />
                    <span className="text-xs font-normal text-muted-foreground ml-1">改道</span>
                  </div>
                </div>
                <div>
                  <div className="text-[11px] text-muted-foreground">24h 异常</div>
                  <div className="text-base font-semibold mono tabular text-[var(--status-err-fg)]">
                    <DigitSwap value={overview?.errors_24h ?? 0} />
                    <span className="text-xs font-normal text-muted-foreground ml-1">异常</span>
                  </div>
                </div>
              </div>

              <Button
                type="button"
                variant="outline"
                size="sm"
                sound={false}
                disabled={liveLogsLoading}
                onClick={() => void fetchLiveLogs()}
                className="h-8 rounded-[8px] px-2.5 text-xs bg-background"
              >
                <RefreshCw className={cn("h-3.5 w-3.5", liveLogsLoading && "animate-spin")} />
                刷新
              </Button>
            </div>
          </div>

          {/* 2-Column Live Grid */}
          <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
            {/* Left: Recent Routing Requests Feed */}
            <Card size="compact" className="lg:col-span-2 rounded-[12px] border-border bg-card gap-3 py-4">
              <CardHeader className="gap-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <CardTitle className="text-sm font-semibold">最近路由请求流水</CardTitle>
                    <CardDescription className="text-xs">
                      点击任意一行可查看完整上游尝试轨迹与延迟详情
                    </CardDescription>
                  </div>
                  <div className="inline-flex items-center gap-1 rounded-[8px] border border-border bg-background p-0.5">
                    {(
                      [
                        { id: "all", label: "全部" },
                        { id: "fallback", label: "仅改道回退" },
                        { id: "error", label: "仅失败" },
                      ] as const
                    ).map((f) => (
                      <button
                        key={f.id}
                        type="button"
                        onClick={() => setLiveFilter(f.id)}
                        className={cn(
                          "px-2.5 py-1 rounded-[6px] text-xs font-medium transition-colors",
                          liveFilter === f.id
                            ? "bg-primary text-primary-foreground"
                            : "text-muted-foreground hover:text-foreground",
                        )}
                      >
                        {f.label}
                      </button>
                    ))}
                  </div>
                </div>
              </CardHeader>

              <CardContent>
                {displayedLiveLogs.length === 0 ? (
                  <div className="rounded-[9px] border border-dashed border-border bg-background py-10 text-center text-xs text-muted-foreground">
                    {liveLogsLoading ? "正在加载最近路由流水…" : "当前筛选条件下暂无路由流水记录"}
                  </div>
                ) : (
                  <div className="divide-y divide-border rounded-[9px] border border-border bg-background overflow-hidden">
                    {displayedLiveLogs.map((log) => {
                      const st = getLogStatusInfo(log);
                      const providerShort =
                        PROVIDER_META[log.provider as ProtocolKind]?.short ?? log.provider;
                      return (
                        <button
                          key={log.id}
                          type="button"
                          onClick={() => onSelectLog?.(log)}
                          className={cn(
                            "w-full text-left flex flex-wrap sm:flex-nowrap items-center justify-between gap-2 px-3 py-2.5 text-xs transition-colors",
                            onSelectLog
                              ? "hover:bg-muted/50 cursor-pointer"
                              : "cursor-default",
                          )}
                        >
                          <div className="flex items-center gap-2 min-w-0 flex-1">
                            <span className="mono text-[11px] text-muted-foreground tabular whitespace-nowrap">
                              {formatTs(log.ts)}
                            </span>
                            <AnimatedBadge size="sm" status={st.status}>
                              {st.label}
                            </AnimatedBadge>
                            <span className="mono text-[10px] uppercase px-1.5 py-0.5 rounded bg-muted text-foreground shrink-0">
                              {log.kind}
                            </span>
                            <div className="min-w-0 truncate mono text-xs text-foreground">
                              <span className="text-muted-foreground">
                                {log.requested_model || "default"}
                              </span>
                              <span className="mx-1 text-muted-foreground">→</span>
                              <span className="font-medium">{providerShort}</span>
                              <span className="text-muted-foreground">
                                {" "}
                                · {log.resolved_model || "-"}
                              </span>
                              {log.key_name ? (
                                <span className="text-muted-foreground/80">
                                  {" "}
                                  ({log.key_name})
                                </span>
                              ) : null}
                            </div>
                          </div>

                          <div className="flex items-center gap-2.5 shrink-0 ml-auto">
                            {log.fallback_used ? (
                              <span className="text-[10px] px-1.5 py-0.5 rounded border border-[var(--status-warn-bd)] bg-[var(--status-warn-bg)] text-[var(--status-warn-fg)] font-medium">
                                改道
                              </span>
                            ) : null}
                            <span className="mono text-[11px] text-muted-foreground tabular w-14 text-right">
                              {log.latency_ms} ms
                            </span>
                            <span className="mono text-[11px] text-foreground tabular w-16 text-right">
                              {formatUsd(log.cost_usd, 4)}
                            </span>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </CardContent>
            </Card>

            {/* Right: Provider & Channel Live Quota Board */}
            <Card size="compact" className="rounded-[12px] border-border bg-card gap-3 py-4">
              <CardHeader className="gap-1">
                <CardTitle className="text-sm font-semibold">供应商与通道实时额度</CardTitle>
                <CardDescription className="text-xs">
                  按协议池实时聚合的月度消耗与通道健康状态
                </CardDescription>
              </CardHeader>

              <CardContent className="space-y-3">
                {CANONICAL_PROTOCOLS.map((proto) => {
                  const meta = PROVIDER_META[proto];
                  const summary = summaryMap.get(proto);
                  const protoChannels = channels.filter((c) => c.protocol === proto);
                  const spent = summary?.spent_usd ?? 0;
                  const limit = summary?.limit_usd ?? 0;
                  const remaining = summary?.remaining_usd ?? 0;
                  const usedRatio =
                    limit > 0 ? Math.min(100, Math.max(0, (spent / limit) * 100)) : 0;
                  const activeCount =
                    summary?.active_channels ??
                    protoChannels.filter((c) => c.enabled && !c.exhausted).length;
                  const totalCount = summary?.total_channels ?? protoChannels.length;

                  return (
                    <div
                      key={proto}
                      className="rounded-[9px] border border-border bg-background p-3 space-y-2"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-1.5 min-w-0">
                          <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-foreground font-medium">
                            {meta.short}
                          </span>
                          <span className="text-xs font-semibold text-foreground truncate">
                            {summary?.label ?? meta.label}
                          </span>
                        </div>
                        <span className="mono text-[11px] text-muted-foreground tabular shrink-0">
                          {activeCount}/{totalCount} 通道
                        </span>
                      </div>

                      <div className="space-y-1">
                        <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                          <div
                            className={cn(
                              "h-full rounded-full transition-all",
                              limit > 0 && usedRatio >= 90
                                ? "bg-[var(--status-err-fg)]"
                                : limit > 0 && usedRatio >= 75
                                  ? "bg-[var(--status-warn-fg)]"
                                  : "bg-foreground/75",
                            )}
                            style={{
                              width: `${limit > 0 ? usedRatio : spent > 0 ? 18 : 0}%`,
                            }}
                          />
                        </div>
                        <div className="flex items-center justify-between text-[11px] text-muted-foreground mono tabular">
                          <span>已用 {formatUsd(spent)}</span>
                          <span>
                            {limit > 0
                              ? `剩余 ${formatUsd(remaining)} / ${formatUsd(limit)}`
                              : "不封顶"}
                          </span>
                        </div>
                      </div>

                      {protoChannels.length > 0 ? (
                        <div className="space-y-1 pt-1.5 border-t border-border/70">
                          {protoChannels.map((ch) => (
                            <div
                              key={ch.id}
                              className="flex items-center justify-between gap-2 text-[11px]"
                            >
                              <div className="flex items-center gap-1.5 min-w-0">
                                <span
                                  className={cn(
                                    "h-1.5 w-1.5 rounded-full shrink-0",
                                    !ch.enabled
                                      ? "bg-muted-foreground/40"
                                      : ch.exhausted
                                        ? "bg-[var(--status-err-fg)]"
                                        : "bg-[var(--status-ok-fg)]",
                                  )}
                                />
                                <span className="text-foreground truncate font-medium">
                                  {ch.name}
                                </span>
                                <span className="mono text-muted-foreground truncate">
                                  {ch.masked_key}
                                </span>
                              </div>
                              <span className="mono text-muted-foreground tabular shrink-0">
                                {ch.monthly_limit_usd > 0
                                  ? `${formatUsd(ch.spent_usd)}/${formatUsd(ch.monthly_limit_usd)}`
                                  : formatUsd(ch.spent_usd)}
                              </span>
                            </div>
                          ))}
                        </div>
                      ) : (
                        <div className="text-[11px] text-muted-foreground pt-1 border-t border-border/70">
                          暂未配置通道
                        </div>
                      )}
                    </div>
                  );
                })}
              </CardContent>
            </Card>
          </div>
        </TabsContent>
      </Tabs>

      {/* Route Group Edit / Create Drawer */}
      <Drawer
        open={drawerOpen}
        onOpenChange={(open) => {
          setDrawerOpen(open);
          if (!open) {
            setConfirmDeleteSlug(null);
            setOpenSelectKey(null);
          }
        }}
        side="right"
        ariaLabel={drawerMode === "create" ? "新建路由组" : "编辑路由组"}
        className="w-[620px] max-w-[95vw] p-0"
      >
        {draft ? (
          <form onSubmit={handleSaveGroup} className="flex h-full flex-col">
            <div className="flex items-center justify-between px-5 py-4 border-b border-border">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <h2 className="text-sm font-semibold text-foreground truncate">
                    {drawerMode === "create"
                      ? "新建路由组"
                      : draft.is_default
                        ? "编辑默认路由组 (default)"
                        : `编辑路由组 · ${draft.slug}`}
                  </h2>
                  {draft.is_default ? (
                    <AnimatedBadge status="info" size="sm" showIcon={false}>
                      默认
                    </AnimatedBadge>
                  ) : null}
                </div>
                <p className="text-xs text-muted-foreground mt-0.5">
                  {draft.is_default
                    ? "保存后直接同步全局通道顺序、自动回退与各协议默认 TTS / STT 模型和音色"
                    : "配置调用标识 (slug)、调度策略与成员协议覆盖参数，保存即热生效"}
                </p>
              </div>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                sound={false}
                aria-label="关闭抽屉"
                onClick={() => setDrawerOpen(false)}
                className="h-8 w-8 rounded-[8px] shrink-0"
              >
                <X className="h-4 w-4" />
              </Button>
            </div>

            <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                <Input
                  label="路由组标识 (slug)"
                  placeholder="group/cn-fast"
                  value={draft.slug}
                  disabled={drawerMode === "edit" || draft.is_default}
                  onChange={(val) => setDraft((prev) => (prev ? { ...prev, slug: val } : prev))}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-card",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label="显示名称"
                  placeholder="中文低延迟组"
                  value={draft.name}
                  onChange={(val) => setDraft((prev) => (prev ? { ...prev, name: val } : prev))}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-card",
                    input: "text-xs",
                  }}
                />
              </div>

              <Input
                label="备注说明（可选）"
                placeholder="例如：优先走国内低延迟 MiMo / MiniMax，额度耗尽自动回退 Gemini"
                value={draft.description}
                onChange={(val) =>
                  setDraft((prev) => (prev ? { ...prev, description: val } : prev))
                }
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-card",
                  input: "text-xs",
                }}
              />

              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 items-center rounded-[10px] border border-border bg-card p-3">
                <div className={cn("space-y-1 relative", openSelectKey === "drawer-strategy" && "z-30")}>
                  <span className="block text-xs font-medium text-muted-foreground">
                    调度策略
                  </span>
                  <Select
                    value={draft.strategy}
                    open={openSelectKey === "drawer-strategy"}
                    onOpenChange={(open) =>
                      setOpenSelectKey(open ? "drawer-strategy" : null)
                    }
                    onValueChange={(val) =>
                      setDraft((prev) =>
                        prev ? { ...prev, strategy: val as "priority" | "quota_first" } : prev,
                      )
                    }
                    sound={false}
                  >
                    <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs bg-background">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="priority" className="text-xs">
                        按顺序 (priority)
                      </SelectItem>
                      <SelectItem value="quota_first" className="text-xs">
                        额度优先 (quota_first)
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                <div className="space-y-2.5 pt-1 sm:pt-4">
                  <Switch
                    sound={false}
                    checked={draft.fallback_enabled}
                    onCheckedChange={(checked) =>
                      setDraft((prev) =>
                        prev ? { ...prev, fallback_enabled: checked } : prev,
                      )
                    }
                    label="允许跨协议自动回退"
                  />
                  {!draft.is_default ? (
                    <Switch
                      sound={false}
                      checked={draft.enabled}
                      onCheckedChange={(checked) =>
                        setDraft((prev) => (prev ? { ...prev, enabled: checked } : prev))
                      }
                      label="启用该路由组"
                    />
                  ) : null}
                </div>
              </div>

              <div className="space-y-2" data-drawer-no-drag="">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-xs font-semibold text-foreground">
                      成员供应商优先级与参数覆盖
                    </div>
                    <p className="text-[11px] text-muted-foreground">
                      拖动左侧手柄调整优先顺序，可单独开关成员及覆盖 TTS / STT 模型与音色
                    </p>
                  </div>
                </div>

                <SortableList
                  items={draft.members}
                  onItemsChange={(next) =>
                    setDraft((prev) => (prev ? { ...prev, members: next } : prev))
                  }
                  getItemLabel={(item) => PROVIDER_META[item.protocol].label}
                  label="成员供应商优先级"
                  labels={{
                    reorder: "拖动或用上下方向键调整 {item} 优先级",
                    undo: "撤销顺序",
                  }}
                  className="max-w-none space-y-2"
                >
                  {(items) => (
                    <>
                      <SortableListGroup
                        aria-label="成员供应商优先级"
                        className="max-w-none space-y-2"
                      >
                        {items.map((member, idx) => {
                          const meta = PROVIDER_META[member.protocol];
                          const summary = summaryMap.get(member.protocol);
                          const ttsOptions = getProtocolModelOptions(
                            member.protocol,
                            "tts",
                            summary,
                            settings,
                          );
                          const sttOptions = getProtocolModelOptions(
                            member.protocol,
                            "stt",
                            summary,
                            settings,
                          );
                          const voiceOptions = getProtocolVoiceOptions(
                            member.protocol,
                            summary,
                          );

                          return (
                            <SortableListItem
                              key={member.id}
                              id={member.id}
                              className={cn(
                                "flex-col items-stretch rounded-[10px] border border-border bg-card p-3 gap-2.5",
                                !member.enabled && "opacity-65",
                              )}
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-2 min-w-0">
                                  <SortableListHandle className="h-7 w-7 rounded-[6px]" />
                                  <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-foreground tabular">
                                    #{idx + 1}
                                  </span>
                                  <span className="mono text-[10px] px-1.5 py-0.5 rounded border border-border bg-background text-foreground">
                                    {meta.short}
                                  </span>
                                  <SortableListItemContent className="min-w-0">
                                    <span className="text-xs font-semibold text-foreground">
                                      {summary?.label ?? meta.label}
                                    </span>
                                  </SortableListItemContent>
                                  {summary ? (
                                    <span className="mono text-[11px] text-muted-foreground tabular hidden sm:inline">
                                      {summary.active_channels}/{summary.total_channels} 通道
                                    </span>
                                  ) : null}
                                </div>

                                <Switch
                                  sound={false}
                                  checked={member.enabled}
                                  ariaLabel={`启用 ${meta.label}`}
                                  onCheckedChange={(checked) =>
                                    updateDraftMember(member.protocol, { enabled: checked })
                                  }
                                  className="scale-90 origin-right"
                                />
                              </div>

                              {member.enabled ? (
                                <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pl-1 pt-1 border-t border-border/70">
                                  <OptionOrCustomField
                                    label="TTS 模型"
                                    value={member.tts_model}
                                    options={ttsOptions}
                                    placeholder={meta.defaultTts}
                                    open={openSelectKey === `${member.protocol}-tts`}
                                    onOpenChange={(open) =>
                                      setOpenSelectKey(open ? `${member.protocol}-tts` : null)
                                    }
                                    onChange={(val) =>
                                      updateDraftMember(member.protocol, { tts_model: val })
                                    }
                                  />
                                  <OptionOrCustomField
                                    label="STT 模型"
                                    value={member.stt_model}
                                    options={sttOptions}
                                    placeholder={meta.defaultStt}
                                    open={openSelectKey === `${member.protocol}-stt`}
                                    onOpenChange={(open) =>
                                      setOpenSelectKey(open ? `${member.protocol}-stt` : null)
                                    }
                                    onChange={(val) =>
                                      updateDraftMember(member.protocol, { stt_model: val })
                                    }
                                  />
                                  <OptionOrCustomField
                                    label="默认音色"
                                    value={member.voice}
                                    options={voiceOptions}
                                    placeholder={meta.defaultVoice}
                                    allowEmptyDefault={!draft.is_default}
                                    emptyLabel="跟随协议默认"
                                    open={openSelectKey === `${member.protocol}-voice`}
                                    onOpenChange={(open) =>
                                      setOpenSelectKey(
                                        open ? `${member.protocol}-voice` : null,
                                      )
                                    }
                                    onChange={(val) =>
                                      updateDraftMember(member.protocol, { voice: val })
                                    }
                                  />
                                  <Input
                                    label="默认风格指令 (instructions，可选)"
                                    placeholder="例如：温柔自然，语速适中"
                                    value={member.instructions}
                                    onChange={(val) =>
                                      updateDraftMember(member.protocol, { instructions: val })
                                    }
                                    classNames={{
                                      label: "text-[11px] font-medium text-muted-foreground mb-1",
                                      field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                                      input: "text-xs",
                                    }}
                                  />
                                </div>
                              ) : null}
                            </SortableListItem>
                          );
                        })}
                      </SortableListGroup>
                      <SortableListUndo />
                    </>
                  )}
                </SortableList>
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 px-5 py-3.5 border-t border-border bg-card/50">
              <div>
                {!draft.is_default && drawerMode === "edit" ? (
                  confirmDeleteSlug === draft.slug ? (
                    <div className="flex items-center gap-1.5">
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        sound={false}
                        disabled={deletingGroup}
                        onClick={() => void handleDeleteGroup(draft.slug)}
                        className="h-8 rounded-[8px] px-2.5 text-xs border-destructive/40 text-destructive hover:bg-destructive/10"
                      >
                        {deletingGroup ? "删除中…" : "确认删除"}
                      </Button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        sound={false}
                        disabled={deletingGroup}
                        onClick={() => setConfirmDeleteSlug(null)}
                        className="h-8 rounded-[8px] px-2 text-xs"
                      >
                        取消
                      </Button>
                    </div>
                  ) : (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      sound={false}
                      onClick={() => setConfirmDeleteSlug(draft.slug)}
                      className="h-8 rounded-[8px] px-2.5 text-xs text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      删除路由组
                    </Button>
                  )
                ) : null}
              </div>

              <div className="flex items-center gap-2 ml-auto">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  sound={false}
                  onClick={() => setDrawerOpen(false)}
                  className="h-8 rounded-[8px] px-3 text-xs"
                >
                  取消
                </Button>
                <StatefulButton
                  type="submit"
                  size="sm"
                  state={groupSaveState}
                  sound={false}
                  loadingText="保存中…"
                  successText="已热生效"
                  errorText="保存失败"
                  className="h-8 rounded-[8px] px-4 text-xs font-medium"
                >
                  {draft.is_default ? "保存默认路由" : "保存路由组"}
                </StatefulButton>
              </div>
            </div>
          </form>
        ) : null}
      </Drawer>
    </div>
  );
}
