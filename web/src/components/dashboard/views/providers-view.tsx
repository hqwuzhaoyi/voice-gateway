"use client";

import {
  Activity,
  ArrowRight,
  Pencil,
  Plus,
  RotateCcw,
  Trash2,
  Volume2,
  X,
} from "lucide-react";
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleIndicator,
  CollapsibleTrigger,
} from "@/components/motion/collapsible";
import { CopyButton } from "@/components/motion/copy-button";
import { Drawer } from "@/components/motion/drawer";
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
import {
  api,
  type AdminSettings,
  type ChannelItem,
  type ProviderSummaryItem,
  type SettingsPatch,
} from "@/lib/api";
import { cn } from "@/lib/utils";
import {
  ProviderSandbox,
  VOICE_GENDER_LABELS,
  getProviderCatalogModels,
  getProviderCatalogVoices,
  getProviderDefaultModels,
} from "../provider-sandbox";
import { PROVIDER_META, type ProtocolKind, formatUsd } from "../types";

export interface ProvidersViewProps {
  channels: ChannelItem[];
  providerSummaries?: ProviderSummaryItem[];
  settings: AdminSettings;
  month: string;
  pricingYear: number;
  addDrawerRequested: boolean;
  onAddDrawerConsumed: () => void;
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

type ProviderTab = "all" | ProtocolKind;
type SortableChannelItem = Omit<ChannelItem, "id"> & { id: string; numId: number };

const PROTOCOLS: ProtocolKind[] = ["gemini", "openai", "minimax", "xiaomi_mimo"];

const MIMO_BASE_PRESETS = [
  { label: "按量 api.xiaomimimo.com/v1", url: "https://api.xiaomimimo.com/v1" },
  { label: "Token Plan token-plan-cn.xiaomimimo.com/v1", url: "https://token-plan-cn.xiaomimimo.com/v1" },
];

function extractHostBadge(urlStr: string): string {
  const trimmed = urlStr.trim();
  if (!trimmed) return "";
  try {
    return new URL(trimmed).host;
  } catch {
    return trimmed.replace(/^https?:\/\//i, "").split("/")[0] ?? trimmed;
  }
}

function parseCapabilities(raw: string): { tts: boolean; stt: boolean } {
  const parts = raw
    .split(",")
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean);
  if (parts.length === 0) return { tts: true, stt: true };
  return {
    tts: parts.includes("tts"),
    stt: parts.includes("stt"),
  };
}

function serializeCapabilities(tts: boolean, stt: boolean): string {
  const out: string[] = [];
  if (tts) out.push("tts");
  if (stt) out.push("stt");
  return out.length > 0 ? out.join(",") : "tts,stt";
}

function defaultSecretPlaceholder(proto: ProtocolKind): string {
  switch (proto) {
    case "gemini":
      return "AIza...";
    case "openai":
      return "sk-...";
    case "minimax":
      return "eyJ...";
    case "xiaomi_mimo":
      return "sk-... / MiMo Key";
  }
}

function buildApiBasePatch(proto: ProtocolKind, apiBase: string): SettingsPatch {
  switch (proto) {
    case "gemini":
      return { gemini_api_base: apiBase };
    case "openai":
      return { openai_api_base: apiBase };
    case "minimax":
      return { minimax_api_base: apiBase };
    case "xiaomi_mimo":
      return { xiaomi_mimo_api_base: apiBase };
  }
}

interface ProviderLedgerStats {
  spentUsd: number;
  limitUsd: number;
  remainingUsd: number;
  requests: number;
  activeChannels: number;
  totalChannels: number;
  apiBase: string;
  ttsModel: string;
  sttModel: string;
  defaultVoice: string;
}

function resolveProviderStats(
  proto: ProtocolKind,
  summary: ProviderSummaryItem | undefined,
  channels: ChannelItem[],
  settings: AdminSettings,
): ProviderLedgerStats {
  const defaults = getProviderDefaultModels(proto, settings);
  if (summary) {
    return {
      spentUsd: summary.spent_usd,
      limitUsd: summary.limit_usd,
      remainingUsd: summary.remaining_usd,
      requests: summary.requests,
      activeChannels: summary.active_channels,
      totalChannels: summary.total_channels,
      apiBase: summary.api_base || defaults.apiBase,
      ttsModel: summary.tts_model || defaults.ttsModel,
      sttModel: summary.stt_model || defaults.sttModel,
      defaultVoice: summary.default_voice || defaults.defaultVoice,
    };
  }
  const chs = channels.filter((c) => c.protocol === proto);
  const spentUsd = chs.reduce((sum, c) => sum + c.spent_usd, 0);
  const limitUsd = chs.reduce(
    (sum, c) => sum + (c.enabled ? c.monthly_limit_usd : 0),
    0,
  );
  const remainingUsd = chs.reduce(
    (sum, c) =>
      sum + (c.enabled && c.monthly_limit_usd > 0 ? c.remaining_usd : 0),
    0,
  );
  const requests = chs.reduce((sum, c) => sum + c.requests, 0);
  const activeChannels = chs.filter((c) => c.enabled && !c.exhausted).length;
  return {
    spentUsd,
    limitUsd,
    remainingUsd,
    requests,
    activeChannels,
    totalChannels: chs.length,
    apiBase: defaults.apiBase,
    ttsModel: defaults.ttsModel,
    sttModel: defaults.sttModel,
    defaultVoice: defaults.defaultVoice,
  };
}

export function ProvidersView({
  channels,
  providerSummaries = [],
  settings,
  month,
  pricingYear,
  addDrawerRequested,
  onAddDrawerConsumed,
  onDataChanged,
  notify,
}: ProvidersViewProps) {
  const [activeTab, setActiveTab] = useState<ProviderTab>("all");

  // Per-provider API base inline draft & save state
  const [baseDrafts, setBaseDrafts] = useState<Record<ProtocolKind, string>>({
    gemini: settings.gemini_api_base,
    openai: settings.openai_api_base,
    minimax: settings.minimax_api_base,
    xiaomi_mimo: settings.xiaomi_mimo_api_base,
  });
  const [baseSaveState, setBaseSaveState] = useState<Record<ProtocolKind, ButtonState>>({
    gemini: "idle",
    openai: "idle",
    minimax: "idle",
    xiaomi_mimo: "idle",
  });

  // Per-provider monthly ledger reset inline confirmation
  const [confirmResetProto, setConfirmResetProto] = useState<ProtocolKind | null>(null);
  const [resettingProto, setResettingProto] = useState<ProtocolKind | null>(null);
  const [probingMinimaxGlobal, setProbingMinimaxGlobal] = useState(false);

  // Per-provider sandbox selected voice (synced when clicking "试听此音色" in catalog)
  const [sandboxVoiceByProto, setSandboxVoiceByProto] = useState<Record<ProtocolKind, string>>({
    gemini: settings.gemini_default_voice,
    openai: settings.openai_default_voice,
    minimax: settings.minimax_default_voice,
    xiaomi_mimo: settings.xiaomi_mimo_default_voice,
  });

  // Add / Edit Channel Drawer
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editingMasked, setEditingMasked] = useState("");
  const [formProtocol, setFormProtocol] = useState<ProtocolKind>("gemini");
  const [formName, setFormName] = useState("");
  const [formSecret, setFormSecret] = useState("");
  const [formApiBase, setFormApiBase] = useState("");
  const [formTtsModel, setFormTtsModel] = useState("");
  const [formSttModel, setFormSttModel] = useState("");
  const [formDefaultVoice, setFormDefaultVoice] = useState("");
  const [formCapTts, setFormCapTts] = useState(true);
  const [formCapStt, setFormCapStt] = useState(true);
  const [formLimit, setFormLimit] = useState("20");
  const [formEnabled, setFormEnabled] = useState(true);
  const [saveChannelState, setSaveChannelState] = useState<ButtonState>("idle");

  // Inline row actions
  const [probingId, setProbingId] = useState<number | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null);

  useEffect(() => {
    setBaseDrafts({
      gemini: settings.gemini_api_base,
      openai: settings.openai_api_base,
      minimax: settings.minimax_api_base,
      xiaomi_mimo: settings.xiaomi_mimo_api_base,
    });
    setSandboxVoiceByProto((prev) => ({
      gemini: prev.gemini || settings.gemini_default_voice,
      openai: prev.openai || settings.openai_default_voice,
      minimax: prev.minimax || settings.minimax_default_voice,
      xiaomi_mimo: prev.xiaomi_mimo || settings.xiaomi_mimo_default_voice,
    }));
  }, [settings]);

  const summaryByProto = useMemo(() => {
    const map = new Map<ProtocolKind, ProviderSummaryItem>();
    for (const item of providerSummaries) {
      map.set(item.protocol, item);
    }
    return map;
  }, [providerSummaries]);

  const applyProtocolDefaults = (proto: ProtocolKind, prevProto?: ProtocolKind) => {
    const nextMeta = PROVIDER_META[proto];
    const prevMeta = prevProto ? PROVIDER_META[prevProto] : null;
    if (!formApiBase.trim() || (prevMeta && formApiBase === prevMeta.defaultBase)) {
      setFormApiBase(nextMeta.defaultBase);
    }
    if (!formTtsModel.trim() || (prevMeta && formTtsModel === prevMeta.defaultTts)) {
      setFormTtsModel(nextMeta.defaultTts);
    }
    if (!formSttModel.trim() || (prevMeta && formSttModel === prevMeta.defaultStt)) {
      setFormSttModel(nextMeta.defaultStt);
    }
    if (!formDefaultVoice.trim() || (prevMeta && formDefaultVoice === prevMeta.defaultVoice)) {
      setFormDefaultVoice(nextMeta.defaultVoice);
    }
  };

  const openCreateDrawer = (initialProto?: ProtocolKind) => {
    const proto: ProtocolKind =
      initialProto ??
      (PROTOCOLS.includes(activeTab as ProtocolKind)
        ? (activeTab as ProtocolKind)
        : "gemini");
    const meta = PROVIDER_META[proto];
    setEditingId(null);
    setEditingMasked("");
    setFormProtocol(proto);
    setFormName("");
    setFormSecret("");
    setFormApiBase(baseDrafts[proto] || meta.defaultBase);
    setFormTtsModel(meta.defaultTts);
    setFormSttModel(meta.defaultStt);
    setFormDefaultVoice(meta.defaultVoice);
    setFormCapTts(true);
    setFormCapStt(true);
    setFormLimit(proto === "gemini" || proto === "openai" ? "20" : "0");
    setFormEnabled(true);
    setDrawerOpen(true);
  };

  const openEditDrawer = (item: ChannelItem) => {
    const caps = parseCapabilities(item.capabilities);
    setEditingId(item.id);
    setEditingMasked(item.masked_key);
    setFormProtocol(item.protocol);
    setFormName(item.name);
    setFormSecret("");
    setFormApiBase(item.api_base);
    setFormTtsModel(item.tts_model);
    setFormSttModel(item.stt_model);
    setFormDefaultVoice(item.default_voice);
    setFormCapTts(caps.tts);
    setFormCapStt(caps.stt);
    setFormLimit(String(item.monthly_limit_usd));
    setFormEnabled(item.enabled);
    setDrawerOpen(true);
  };

  useEffect(() => {
    if (addDrawerRequested) {
      openCreateDrawer();
      onAddDrawerConsumed();
    }
  }, [addDrawerRequested]);

  const handleProtocolChange = (nextProtoStr: string) => {
    const nextProto = nextProtoStr as ProtocolKind;
    const prevProto = formProtocol;
    setFormProtocol(nextProto);
    if (editingId === null) {
      applyProtocolDefaults(nextProto, prevProto);
    }
  };

  const handleReorder = async (
    filterProto: ProtocolKind | "all",
    nextSubset: SortableChannelItem[],
  ) => {
    try {
      let fullIds: number[];
      if (filterProto === "all") {
        fullIds = nextSubset.map((k) => k.numId);
      } else {
        const subsetIdsQueue = nextSubset.map((k) => k.numId);
        fullIds = channels.map((ch) =>
          ch.protocol === filterProto ? (subsetIdsQueue.shift() ?? ch.id) : ch.id,
        );
      }
      await api.reorderChannels(fullIds);
      notify("success", "通道优先级顺序已更新");
      await onDataChanged();
    } catch (err) {
      notify("error", "排序保存失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleToggleEnabled = async (item: ChannelItem, nextEnabled: boolean) => {
    try {
      await api.updateChannel(item.id, { enabled: nextEnabled });
      notify(
        "success",
        nextEnabled ? `已启用「${item.name}」` : `已禁用「${item.name}」`,
      );
      await onDataChanged();
    } catch (err) {
      notify("error", "状态更新失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleProbeChannel = async (item: ChannelItem) => {
    setProbingId(item.id);
    try {
      const res = await api.testChannel(item.id);
      if (res.ok) {
        notify(
          "success",
          `${item.name} 连通正常`,
          `${res.protocol} · ${res.target ?? ""} · ${res.latency_ms ?? 0} ms`,
        );
      } else {
        notify("error", `${item.name} 探测异常`, res.error);
      }
    } catch (err) {
      notify("error", `${item.name} 探测失败`, err instanceof Error ? err.message : undefined);
    } finally {
      setProbingId(null);
    }
  };

  const handleProbeMinimaxGlobal = async () => {
    setProbingMinimaxGlobal(true);
    try {
      const res = await api.testMinimax();
      if (res.ok) {
        notify(
          "success",
          "全局 MiniMax 连通正常",
          `${res.model ?? ""} · ${res.latency_ms ?? 0} ms`,
        );
      } else {
        notify("error", "全局 MiniMax 探测异常", res.error);
      }
    } catch (err) {
      notify("error", "全局 MiniMax 探测失败", err instanceof Error ? err.message : undefined);
    } finally {
      setProbingMinimaxGlobal(false);
    }
  };

  const handleResetChannel = async (item: ChannelItem) => {
    try {
      await api.resetChannel(item.id, false);
      notify("success", `${item.name} 已恢复可用状态`, "保留本月已计费用，仅清除耗尽标记");
      await onDataChanged();
    } catch (err) {
      notify("error", "复位失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleDeleteChannel = async (item: ChannelItem) => {
    try {
      await api.deleteChannel(item.id);
      setConfirmDeleteId(null);
      notify("success", `已删除通道「${item.name}」`);
      await onDataChanged();
    } catch (err) {
      notify("error", "删除失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleSaveChannelSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const limitNum = Number(formLimit);
    if (!formName.trim() || !Number.isFinite(limitNum) || limitNum < 0) {
      notify("error", "请填写有效名称和月度封顶金额（USD >= 0，0 表示不封顶）");
      return;
    }
    if (!formCapTts && !formCapStt) {
      notify("error", "请至少启用 TTS 或 STT 中的一项能力");
      return;
    }
    if (editingId === null && !formSecret.trim()) {
      notify("error", `新建 ${PROVIDER_META[formProtocol].label} 通道必须填写 API Key`);
      return;
    }
    setSaveChannelState("loading");
    const capsStr = serializeCapabilities(formCapTts, formCapStt);
    try {
      if (editingId !== null) {
        await api.updateChannel(editingId, {
          name: formName.trim(),
          protocol: formProtocol,
          api_key: formSecret.trim() ? formSecret.trim() : undefined,
          api_base: formApiBase.trim(),
          tts_model: formTtsModel.trim(),
          stt_model: formSttModel.trim(),
          default_voice: formDefaultVoice.trim(),
          capabilities: capsStr,
          monthly_limit_usd: limitNum,
          enabled: formEnabled,
        });
        notify("success", `已更新通道「${formName.trim()}」`);
      } else {
        await api.createChannel({
          name: formName.trim(),
          protocol: formProtocol,
          api_key: formSecret.trim(),
          api_base: formApiBase.trim(),
          tts_model: formTtsModel.trim(),
          stt_model: formSttModel.trim(),
          default_voice: formDefaultVoice.trim(),
          capabilities: capsStr,
          monthly_limit_usd: limitNum,
          enabled: formEnabled,
        });
        notify("success", `已添加通道「${formName.trim()}」`);
      }
      setSaveChannelState("success");
      await onDataChanged();
      setTimeout(() => {
        setSaveChannelState("idle");
        setDrawerOpen(false);
      }, 320);
    } catch (err) {
      setSaveChannelState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setSaveChannelState("idle"), 1500);
    }
  };

  const handleSaveProviderBase = async (proto: ProtocolKind, e: FormEvent) => {
    e.preventDefault();
    const cleaned = baseDrafts[proto].trim();
    if (!cleaned) {
      notify("error", "API Base URL 不能为空");
      return;
    }
    setBaseSaveState((prev) => ({ ...prev, [proto]: "loading" }));
    try {
      await api.updateSettings(buildApiBasePatch(proto, cleaned));
      setBaseSaveState((prev) => ({ ...prev, [proto]: "success" }));
      notify("success", `${PROVIDER_META[proto].label} API Base URL 已保存`);
      await onDataChanged();
    } catch (err) {
      setBaseSaveState((prev) => ({ ...prev, [proto]: "error" }));
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
    } finally {
      setTimeout(() => {
        setBaseSaveState((prev) => ({ ...prev, [proto]: "idle" }));
      }, 1400);
    }
  };

  const handleResetProviderLedger = async (proto: ProtocolKind) => {
    setResettingProto(proto);
    try {
      const res = await api.resetProviderLedger(proto);
      setConfirmResetProto(null);
      notify(
        "success",
        `已清空 ${PROVIDER_META[proto].label} ${res.month} 月度账本`,
        "其他供应商账本不受影响",
      );
      await onDataChanged();
    } catch (err) {
      notify("error", "账本重置失败", err instanceof Error ? err.message : undefined);
    } finally {
      setResettingProto(null);
    }
  };

  const handleAuditionVoice = (proto: ProtocolKind, voiceId: string) => {
    setSandboxVoiceByProto((prev) => ({ ...prev, [proto]: voiceId }));
    notify("info", `已选入音色「${voiceId}」至下方试听台`);
    if (typeof document !== "undefined") {
      document
        .getElementById(`provider-sandbox-${proto}`)
        ?.scrollIntoView({ behavior: "smooth", block: "nearest" });
    }
  };

  const renderChannelPool = (filterProto: ProtocolKind | "all") => {
    const filtered =
      filterProto === "all"
        ? channels
        : channels.filter((c) => c.protocol === filterProto);

    const sortableItems: SortableChannelItem[] = filtered.map((c) => ({
      ...c,
      id: `ch-${c.id}`,
      numId: c.id,
    }));

    const title =
      filterProto === "all"
        ? "全部上游协议通道"
        : `${PROVIDER_META[filterProto].label} API Keys / 通道池`;
    const subtitle =
      filterProto === "all"
        ? "同协议内按从上到下优先级顺次调度；拖动左侧手柄调整顺序，点上方供应商卡片可进入专属配置与试听台"
        : "按从上到下优先级顺次调度；拖动手柄调整优先级，单条通道可单独探测、启用或设置月度封顶";

    return (
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">{title}</h2>
            <p className="text-xs text-muted-foreground">{subtitle}</p>
          </div>
          <Button
            variant="primary"
            size="sm"
            sound={false}
            onClick={() => openCreateDrawer(filterProto === "all" ? "gemini" : filterProto)}
            className="h-8 px-3 rounded-[8px] text-xs"
          >
            <Plus className="h-3.5 w-3.5" />
            添加通道
          </Button>
        </div>

        {sortableItems.length === 0 ? (
          <div className="rounded-[8px] border border-dashed border-border py-8 text-center text-xs text-muted-foreground">
            当前分类暂无配置通道，点击右上角「添加通道」即可接入。
          </div>
        ) : (
          <SortableList
            items={sortableItems}
            onItemsChange={(next) => void handleReorder(filterProto, next)}
            getItemLabel={(item) => item.name}
            label="上游通道优先级排序"
            labels={{
              reorder: "拖动或用上下方向键调整 {item} 优先级",
              undo: "撤销排序",
            }}
            className="max-w-none space-y-2"
          >
            {(listItems) => (
              <>
                <SortableListGroup
                  aria-label="上游通道优先级排序"
                  className="max-w-none space-y-2"
                >
                  {listItems.map((item, idx) => {
                    const raw = channels.find((c) => c.id === item.numId);
                    if (!raw) return null;
                    const meta = PROVIDER_META[raw.protocol];
                    const caps = parseCapabilities(raw.capabilities);
                    const hasCap = raw.monthly_limit_usd > 0;
                    const pct = hasCap
                      ? Math.min(100, (raw.spent_usd / raw.monthly_limit_usd) * 100)
                      : 100;
                    const hostBadge = extractHostBadge(raw.api_base);
                    const isDeleting = confirmDeleteId === raw.id;

                    return (
                      <SortableListItem
                        key={item.id}
                        id={item.id}
                        className="rounded-[10px] border border-border bg-background p-3 gap-2.5 flex-wrap sm:flex-nowrap"
                      >
                        <SortableListHandle className="h-8 w-8 rounded-[7px]" />
                        <SortableListItemContent className="space-y-2 basis-[calc(100%-3rem)] sm:basis-auto">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                              <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
                                #{idx + 1}
                              </span>
                              <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-foreground/10 text-foreground font-medium">
                                {meta?.short ?? raw.protocol}
                              </span>
                              <span className="text-sm font-medium text-foreground truncate">
                                {raw.name}
                              </span>
                              <span className="mono text-xs text-muted-foreground">
                                {raw.masked_key}
                              </span>
                              {hostBadge ? (
                                <span className="mono text-[11px] px-1.5 py-0.5 rounded border border-border bg-card text-muted-foreground truncate max-w-[200px]">
                                  {hostBadge}
                                </span>
                              ) : null}
                              {caps.tts ? (
                                <span className="mono text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground">
                                  TTS
                                </span>
                              ) : null}
                              {caps.stt ? (
                                <span className="mono text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground">
                                  STT
                                </span>
                              ) : null}
                              {!raw.enabled ? (
                                <AnimatedBadge size="sm" status="neutral">
                                  已禁用
                                </AnimatedBadge>
                              ) : raw.exhausted ? (
                                <AnimatedBadge size="sm" status="danger">
                                  已耗尽
                                </AnimatedBadge>
                              ) : (
                                <AnimatedBadge size="sm" status="success">
                                  可用
                                </AnimatedBadge>
                              )}
                            </div>

                            <div className="flex items-center gap-2 shrink-0">
                              <span className="mono tabular text-xs text-foreground">
                                {hasCap
                                  ? `${formatUsd(raw.spent_usd)} / ${formatUsd(raw.monthly_limit_usd)}`
                                  : `${formatUsd(raw.spent_usd)} · 不限额 (${raw.requests} 次)`}
                              </span>
                              <Switch
                                checked={raw.enabled}
                                onCheckedChange={(v) => void handleToggleEnabled(raw, v)}
                                sound={false}
                                ariaLabel={`切换 ${raw.name} 启用状态`}
                              />
                            </div>
                          </div>

                          <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                            <div
                              className={
                                !raw.enabled
                                  ? "h-full rounded-full bg-muted-foreground/40"
                                  : raw.exhausted
                                    ? "h-full rounded-full bg-[var(--status-err-fg)]"
                                    : hasCap
                                      ? "h-full rounded-full bg-foreground"
                                      : "h-full rounded-full bg-[var(--status-ok-fg)]"
                              }
                              style={{ width: `${pct}%` }}
                            />
                          </div>

                          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                            <span className="mono tabular truncate">
                              {raw.tts_model ? `TTS ${raw.tts_model}` : ""}
                              {raw.tts_model && raw.stt_model ? " · " : ""}
                              {raw.stt_model ? `STT ${raw.stt_model}` : ""}
                              {raw.default_voice ? ` · ${raw.default_voice}` : ""}
                            </span>
                            <div className="flex items-center gap-1.5 shrink-0">
                              <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                sound={false}
                                disabled={probingId === raw.id}
                                onClick={() => void handleProbeChannel(raw)}
                                className="h-7 px-2 rounded-[6px] text-xs"
                              >
                                <Activity className="h-3 w-3" />
                                {probingId === raw.id ? "探测中…" : "测试"}
                              </Button>
                              {raw.exhausted ? (
                                <Button
                                  type="button"
                                  variant="outline"
                                  size="sm"
                                  sound={false}
                                  onClick={() => void handleResetChannel(raw)}
                                  className="h-7 px-2 rounded-[6px] text-xs"
                                >
                                  <RotateCcw className="h-3 w-3" />
                                  复位
                                </Button>
                              ) : null}
                              <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                sound={false}
                                onClick={() => openEditDrawer(raw)}
                                className="h-7 px-2 rounded-[6px] text-xs"
                              >
                                <Pencil className="h-3 w-3" />
                                编辑
                              </Button>
                              {isDeleting ? (
                                <div className="flex items-center gap-1">
                                  <Button
                                    type="button"
                                    variant="outline"
                                    size="sm"
                                    sound={false}
                                    onClick={() => void handleDeleteChannel(raw)}
                                    className="h-7 px-2 rounded-[6px] text-xs text-destructive border-destructive/40"
                                  >
                                    确认删除
                                  </Button>
                                  <Button
                                    type="button"
                                    variant="ghost"
                                    size="sm"
                                    sound={false}
                                    onClick={() => setConfirmDeleteId(null)}
                                    className="h-7 px-2 rounded-[6px] text-xs"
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
                                  onClick={() => setConfirmDeleteId(raw.id)}
                                  className="h-7 px-2 rounded-[6px] text-xs text-muted-foreground hover:text-destructive"
                                >
                                  <Trash2 className="h-3 w-3" />
                                  删除
                                </Button>
                              )}
                            </div>
                          </div>
                        </SortableListItemContent>
                      </SortableListItem>
                    );
                  })}
                </SortableListGroup>
                <div className="flex justify-end pt-1">
                  <SortableListUndo className="h-7 px-2.5 text-xs rounded-[7px]" />
                </div>
              </>
            )}
          </SortableList>
        )}
      </section>
    );
  };

  const renderProviderDetail = (proto: ProtocolKind) => {
    const meta = PROVIDER_META[proto];
    const summary = summaryByProto.get(proto);
    const stats = resolveProviderStats(proto, summary, channels, settings);
    const models = getProviderCatalogModels(proto, summary, settings);
    const voices = getProviderCatalogVoices(proto, summary, settings);
    const hasCap = stats.limitUsd > 0;
    const pct = hasCap
      ? Math.min(100, (stats.spentUsd / stats.limitUsd) * 100)
      : stats.activeChannels > 0
        ? 100
        : 0;
    const isOverLimit = hasCap && stats.spentUsd >= stats.limitUsd;
    const isConfirmingReset = confirmResetProto === proto;
    const currentSandboxVoice = sandboxVoiceByProto[proto] || stats.defaultVoice;

    return (
      <div className="space-y-4">
        {/* A. Monthly Ledger & Connection Config Card */}
        <section className="rounded-[10px] border border-border bg-card p-4 space-y-4">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div>
              <div className="flex flex-wrap items-center gap-2">
                <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-foreground/10 text-foreground font-medium">
                  {meta.short}
                </span>
                <h2 className="text-sm font-semibold text-foreground">
                  {meta.label} 月度账本与连接配置
                </h2>
                <span className="mono text-[11px] px-1.5 py-0.5 rounded border border-border bg-background text-muted-foreground">
                  {month} (UTC)
                </span>
                {proto === "gemini" ? (
                  <span className="mono text-[11px] px-1.5 py-0.5 rounded border border-border bg-background text-muted-foreground">
                    {pricingYear} 年费率
                  </span>
                ) : null}
                {proto === "openai" ? (
                  <span className="mono text-[11px] px-1.5 py-0.5 rounded border border-border bg-background text-muted-foreground">
                    支持 /v1/realtime WebSocket 代理与断线前通道容灾
                  </span>
                ) : null}
              </div>
              <p className="text-xs text-muted-foreground mt-0.5">{meta.desc}</p>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              {proto === "minimax" && settings.minimax_configured ? (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  sound={false}
                  disabled={probingMinimaxGlobal}
                  onClick={() => void handleProbeMinimaxGlobal()}
                  className="h-8 px-2.5 rounded-[8px] text-xs"
                >
                  <Activity className="h-3.5 w-3.5" />
                  {probingMinimaxGlobal ? "探测中…" : "探测全局 MiniMax"}
                </Button>
              ) : null}

              {isConfirmingReset ? (
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-xs text-destructive font-medium">
                    确认清空 {meta.label} 本月 {month} 账本？
                  </span>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    sound={false}
                    disabled={resettingProto === proto}
                    onClick={() => void handleResetProviderLedger(proto)}
                    className="h-8 px-2.5 rounded-[8px] text-xs text-destructive border-destructive/40"
                  >
                    {resettingProto === proto ? "清零中…" : "确认清空"}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    sound={false}
                    onClick={() => setConfirmResetProto(null)}
                    className="h-8 px-2.5 rounded-[8px] text-xs"
                  >
                    取消
                  </Button>
                </div>
              ) : (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  sound={false}
                  onClick={() => setConfirmResetProto(proto)}
                  className="h-8 px-3 rounded-[8px] text-xs"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  重置 {meta.label} 本月账本
                </Button>
              )}
            </div>
          </div>

          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
            <div className="rounded-[8px] border border-border bg-background px-3 py-2.5">
              <div className="text-[11px] text-muted-foreground">本月已用</div>
              <div className="mono tabular text-sm font-semibold text-foreground mt-0.5">
                {formatUsd(stats.spentUsd)}
              </div>
            </div>
            <div className="rounded-[8px] border border-border bg-background px-3 py-2.5">
              <div className="text-[11px] text-muted-foreground">月度封顶 / 剩余</div>
              <div className="mono tabular text-sm font-semibold text-foreground mt-0.5">
                {hasCap
                  ? `${formatUsd(stats.remainingUsd)} / ${formatUsd(stats.limitUsd)}`
                  : "不封顶"}
              </div>
            </div>
            <div className="rounded-[8px] border border-border bg-background px-3 py-2.5">
              <div className="text-[11px] text-muted-foreground">本月请求</div>
              <div className="mono tabular text-sm font-semibold text-foreground mt-0.5">
                {stats.requests} 次
              </div>
            </div>
            <div className="rounded-[8px] border border-border bg-background px-3 py-2.5">
              <div className="text-[11px] text-muted-foreground">可用通道</div>
              <div className="mono tabular text-sm font-semibold text-foreground mt-0.5">
                {stats.activeChannels} / {stats.totalChannels}
              </div>
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
              <div
                className={
                  isOverLimit
                    ? "h-full rounded-full bg-[var(--status-err-fg)]"
                    : "h-full rounded-full bg-foreground"
                }
                style={{ width: `${pct}%` }}
              />
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
              <span className="mono">
                当前默认参数：TTS {stats.ttsModel} · STT {stats.sttModel} · 音色 {stats.defaultVoice}
              </span>
              <span>默认模型与全局回退可在「路由 Router → default 路由组」调整</span>
            </div>
          </div>

          <form
            onSubmit={(e) => void handleSaveProviderBase(proto, e)}
            className="pt-3 border-t border-border space-y-2"
          >
            <div className="flex flex-col sm:flex-row sm:items-end gap-2">
              <div className="flex-1">
                <Input
                  label={`${meta.label} 全局 API Base URL（单条通道留空时继承此地址）`}
                  placeholder={meta.defaultBase}
                  value={baseDrafts[proto]}
                  onChange={(v) =>
                    setBaseDrafts((prev) => ({ ...prev, [proto]: v }))
                  }
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-8 rounded-[8px] px-3 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
              </div>
              <StatefulButton
                type="submit"
                size="sm"
                variant="outline"
                state={baseSaveState[proto]}
                sound={false}
                loadingText="保存中…"
                successText="已保存"
                errorText="失败"
                className="h-8 px-3.5 rounded-[8px] text-xs shrink-0"
              >
                保存连接地址
              </StatefulButton>
            </div>

            {proto === "xiaomi_mimo" ? (
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[11px] text-muted-foreground">快速填入：</span>
                {MIMO_BASE_PRESETS.map((preset) => (
                  <button
                    key={preset.url}
                    type="button"
                    onClick={() =>
                      setBaseDrafts((prev) => ({ ...prev, xiaomi_mimo: preset.url }))
                    }
                    className="text-[11px] mono px-2 py-0.5 rounded border border-border bg-background hover:bg-muted text-muted-foreground hover:text-foreground transition-colors cursor-pointer"
                  >
                    {preset.label}
                  </button>
                ))}
              </div>
            ) : null}
          </form>
        </section>

        {/* B. API Keys / Channels Pool */}
        {renderChannelPool(proto)}

        {/* C. Available Models & Voices Catalog (Collapsible) */}
        <section className="rounded-[10px] border border-border bg-card overflow-hidden">
          <Collapsible defaultOpen={false}>
            <CollapsibleTrigger className="min-h-11 rounded-none px-4 py-3 hover:bg-muted/40">
              <div className="flex flex-wrap items-center gap-2 min-w-0">
                <span className="text-sm font-semibold text-foreground">
                  可用模型与指定音色目录
                </span>
                <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground tabular">
                  {models.length} 模型 · {voices.length} 音色
                </span>
                <span className="text-xs text-muted-foreground truncate">
                  点击展开复制模型/音色 ID，或直接一键送入下方试听台
                </span>
              </div>
              <CollapsibleIndicator />
            </CollapsibleTrigger>

            <CollapsibleContent contentClassName="px-4 pb-4 pt-1 space-y-4 border-t border-border">
              {/* Models */}
              <div className="space-y-2 pt-2">
                <div className="text-xs font-medium text-muted-foreground">
                  官方支持模型 ({models.length})
                </div>
                <div className="rounded-[8px] border border-border bg-background divide-y divide-border">
                  {models.map((m) => (
                    <div
                      key={m.id}
                      className="px-3 py-2 flex flex-wrap items-center justify-between gap-2"
                    >
                      <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                        <span className="mono text-xs font-medium text-foreground">
                          {m.id}
                        </span>
                        {m.is_default ? (
                          <AnimatedBadge size="sm" status="success">
                            默认
                          </AnimatedBadge>
                        ) : null}
                        {m.capabilities.map((cap) => (
                          <span
                            key={cap}
                            className="mono uppercase text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground"
                          >
                            {cap}
                          </span>
                        ))}
                        {m.note ? (
                          <span className="text-xs text-muted-foreground">
                            {m.note}
                          </span>
                        ) : null}
                      </div>
                      <CopyButton
                        value={m.id}
                        sound={false}
                        showLabel
                        labels={{ copy: "复制", copied: "已复制" }}
                        className="h-7 px-2 rounded-[6px] text-xs shrink-0"
                      />
                    </div>
                  ))}
                </div>
              </div>

              {/* Voices */}
              <div className="space-y-2">
                <div className="text-xs font-medium text-muted-foreground">
                  官方指定音色 ({voices.length})
                </div>
                <div className="rounded-[8px] border border-border bg-background divide-y divide-border">
                  {voices.map((v) => {
                    const genderLabel = VOICE_GENDER_LABELS[v.gender] ?? v.gender;
                    const isSelectedForAudition = currentSandboxVoice === v.id;
                    return (
                      <div
                        key={v.id}
                        className="px-3 py-2 flex flex-wrap items-center justify-between gap-2"
                      >
                        <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                          <span className="mono text-xs font-medium text-foreground">
                            {v.id}
                          </span>
                          {v.label && v.label !== v.id ? (
                            <span className="text-xs text-foreground/80">
                              {v.label}
                            </span>
                          ) : null}
                          {genderLabel ? (
                            <span className="text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground">
                              {genderLabel}
                            </span>
                          ) : null}
                          {v.is_default ? (
                            <AnimatedBadge size="sm" status="success">
                              默认
                            </AnimatedBadge>
                          ) : null}
                          {v.note ? (
                            <span className="text-xs text-muted-foreground">
                              {v.note}
                            </span>
                          ) : null}
                        </div>

                        <div className="flex items-center gap-1.5 shrink-0">
                          <CopyButton
                            value={v.id}
                            sound={false}
                            labels={{ copy: "复制音色 ID", copied: "已复制" }}
                            className="h-7 px-2 rounded-[6px] text-xs"
                          />
                          <Button
                            type="button"
                            variant={isSelectedForAudition ? "primary" : "outline"}
                            size="sm"
                            sound={false}
                            onClick={() => handleAuditionVoice(proto, v.id)}
                            className="h-7 px-2.5 rounded-[6px] text-xs"
                          >
                            <Volume2 className="h-3 w-3" />
                            试听此音色
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </CollapsibleContent>
          </Collapsible>
        </section>

        {/* D. Dedicated Live TTS & STT Roundtrip Sandbox */}
        <ProviderSandbox
          protocol={proto}
          summary={summary}
          channels={channels}
          settings={settings}
          isActive={activeTab === proto}
          selectedVoice={currentSandboxVoice}
          onSelectedVoiceChange={(v) =>
            setSandboxVoiceByProto((prev) => ({ ...prev, [proto]: v }))
          }
          onDataChanged={onDataChanged}
          notify={notify}
        />
      </div>
    );
  };

  return (
    <div className="space-y-5">
      <Tabs
        value={activeTab}
        onValueChange={(v) => {
          setConfirmResetProto(null);
          setActiveTab(v as ProviderTab);
        }}
        sound={false}
      >
        <TabsList className="h-9 flex-wrap">
          <TabsTrigger value="all" className="text-xs px-3 py-1.5">
            全部供应商 ({channels.length})
          </TabsTrigger>
          <TabsTrigger value="gemini" className="text-xs px-3 py-1.5">
            Gemini ({channels.filter((c) => c.protocol === "gemini").length})
          </TabsTrigger>
          <TabsTrigger value="openai" className="text-xs px-3 py-1.5">
            OpenAI ({channels.filter((c) => c.protocol === "openai").length})
          </TabsTrigger>
          <TabsTrigger value="minimax" className="text-xs px-3 py-1.5">
            MiniMax ({channels.filter((c) => c.protocol === "minimax").length})
          </TabsTrigger>
          <TabsTrigger value="xiaomi_mimo" className="text-xs px-3 py-1.5">
            小米 MiMo ({channels.filter((c) => c.protocol === "xiaomi_mimo").length})
          </TabsTrigger>
        </TabsList>

        <TabsContent value="all" className="mt-4 space-y-4">
          {/* 4-Provider Overview Strip */}
          <div className="grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-4 gap-3">
            {PROTOCOLS.map((proto) => {
              const meta = PROVIDER_META[proto];
              const summary = summaryByProto.get(proto);
              const stats = resolveProviderStats(proto, summary, channels, settings);
              const hasCap = stats.limitUsd > 0;
              const pct = hasCap
                ? Math.min(100, (stats.spentUsd / stats.limitUsd) * 100)
                : stats.activeChannels > 0
                  ? 100
                  : 0;
              const isOverLimit = hasCap && stats.spentUsd >= stats.limitUsd;
              const hostBadge = extractHostBadge(stats.apiBase);

              return (
                <div
                  key={proto}
                  className="rounded-[10px] border border-border bg-card p-3.5 space-y-2.5 flex flex-col justify-between"
                >
                  <div className="space-y-2">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-foreground/10 text-foreground font-medium shrink-0">
                          {meta.short}
                        </span>
                        <span className="text-sm font-semibold text-foreground truncate">
                          {meta.label}
                        </span>
                      </div>
                      <AnimatedBadge
                        size="sm"
                        status={stats.activeChannels > 0 ? "success" : "neutral"}
                      >
                        {stats.activeChannels}/{stats.totalChannels} 通道
                      </AnimatedBadge>
                    </div>

                    <div className="flex items-baseline justify-between gap-2">
                      <span className="mono tabular text-base font-semibold text-foreground">
                        {formatUsd(stats.spentUsd)}
                      </span>
                      <span className="mono tabular text-[11px] text-muted-foreground">
                        {hasCap ? `/ ${formatUsd(stats.limitUsd)}` : "不封顶"}
                      </span>
                    </div>

                    <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                      <div
                        className={
                          isOverLimit
                            ? "h-full rounded-full bg-[var(--status-err-fg)]"
                            : stats.activeChannels > 0
                              ? "h-full rounded-full bg-foreground"
                              : "h-full rounded-full bg-muted-foreground/30"
                        }
                        style={{ width: `${pct}%` }}
                      />
                    </div>
                  </div>

                  <div className="flex items-center justify-between gap-2 pt-1 border-t border-border/70 text-[11px] text-muted-foreground">
                    <span className="mono tabular truncate">
                      {stats.requests} 次 · {hostBadge || meta.defaultTts}
                    </span>
                    <button
                      type="button"
                      onClick={() => setActiveTab(proto)}
                      className="inline-flex items-center gap-1 font-medium text-foreground hover:underline cursor-pointer shrink-0"
                    >
                      管理与试听
                      <ArrowRight className="h-3 w-3" />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>

          {renderChannelPool("all")}

          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[10px] border border-border bg-card px-4 py-2.5 text-xs text-muted-foreground">
            <span>
              当前统计周期 <span className="mono text-foreground">{month} (UTC)</span> · Gemini 定价表 <span className="mono text-foreground">{pricingYear} 年费率</span>
            </span>
            <span>
              各供应商独立账本重置与实时试听台请点击上方对应标签页；全局默认模型与回退链路在「路由 Router」管理
            </span>
          </div>
        </TabsContent>

        {PROTOCOLS.map((proto) => (
          <TabsContent key={proto} value={proto} className="mt-4">
            {renderProviderDetail(proto)}
          </TabsContent>
        ))}
      </Tabs>

      {/* Unified Add / Edit Channel Drawer */}
      <Drawer
        open={drawerOpen}
        onOpenChange={setDrawerOpen}
        side="right"
        ariaLabel={editingId !== null ? `编辑通道 ${formName}` : "添加上游协议通道"}
        className="w-[460px] max-w-[92vw] p-0"
      >
        <form onSubmit={handleSaveChannelSubmit} className="flex h-full flex-col">
          <div className="flex items-center justify-between px-5 py-4 border-b border-border">
            <div>
              <h3 className="text-sm font-semibold text-foreground">
                {editingId !== null
                  ? `编辑通道 · ${formName}`
                  : "添加上游协议通道"}
              </h3>
              <p className="text-xs text-muted-foreground mt-0.5">
                明文 Key 仅单向写入 SQLite，接口始终仅返回末尾 4 位掩码
              </p>
            </div>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              sound={false}
              aria-label="关闭抽屉"
              onClick={() => setDrawerOpen(false)}
              className="h-8 w-8 rounded-[8px]"
            >
              <X className="h-4 w-4" />
            </Button>
          </div>

          <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
            <div className="space-y-1">
              <label className="block text-xs font-medium text-muted-foreground">
                上游协议类型
              </label>
              <Select
                value={formProtocol}
                onValueChange={handleProtocolChange}
                sound={false}
              >
                <SelectTrigger className="h-9 rounded-[8px] text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {PROTOCOLS.map((p) => (
                    <SelectItem key={p} value={p} className="text-xs">
                      {PROVIDER_META[p].label} ({PROVIDER_META[p].short})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <Input
              label="通道名称"
              placeholder={`例如 ${formProtocol === "xiaomi_mimo" ? "mimo-main" : formProtocol === "openai" ? "oai-primary" : formProtocol === "minimax" ? "mm-cn" : "ultra"}`}
              value={formName}
              onChange={setFormName}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <Input
              label={
                editingId !== null
                  ? `API Key（留空保留 ${editingMasked}）`
                  : `${PROVIDER_META[formProtocol].label} API Key`
              }
              type="password"
              placeholder={defaultSecretPlaceholder(formProtocol)}
              value={formSecret}
              onChange={setFormSecret}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <div className="space-y-1.5">
              <Input
                label="API Base URL（可选，留空沿用全局）"
                placeholder={PROVIDER_META[formProtocol].defaultBase}
                value={formApiBase}
                onChange={setFormApiBase}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              {formProtocol === "xiaomi_mimo" ? (
                <div className="flex flex-wrap items-center gap-1.5">
                  {MIMO_BASE_PRESETS.map((preset) => (
                    <button
                      key={preset.url}
                      type="button"
                      onClick={() => setFormApiBase(preset.url)}
                      className="text-[11px] mono px-2 py-0.5 rounded border border-border bg-background hover:bg-muted text-muted-foreground hover:text-foreground transition-colors cursor-pointer"
                    >
                      {preset.label}
                    </button>
                  ))}
                </div>
              ) : null}
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <Input
                label="通道默认 TTS 模型"
                placeholder={PROVIDER_META[formProtocol].defaultTts}
                value={formTtsModel}
                onChange={setFormTtsModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="通道默认 STT 模型"
                placeholder={PROVIDER_META[formProtocol].defaultStt}
                value={formSttModel}
                onChange={setFormSttModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
            </div>

            <Input
              label="通道默认音色（可选）"
              placeholder={PROVIDER_META[formProtocol].defaultVoice}
              value={formDefaultVoice}
              onChange={setFormDefaultVoice}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <div className="space-y-1.5">
              <div className="text-xs font-medium text-muted-foreground">支持能力</div>
              <div className="flex items-center gap-4">
                <label className="inline-flex items-center gap-1.5 text-xs text-foreground cursor-pointer">
                  <input
                    type="checkbox"
                    checked={formCapTts}
                    onChange={(e) => setFormCapTts(e.target.checked)}
                    className="h-3.5 w-3.5 rounded border-border accent-foreground"
                  />
                  TTS 语音合成
                </label>
                <label className="inline-flex items-center gap-1.5 text-xs text-foreground cursor-pointer">
                  <input
                    type="checkbox"
                    checked={formCapStt}
                    onChange={(e) => setFormCapStt(e.target.checked)}
                    className="h-3.5 w-3.5 rounded border-border accent-foreground"
                  />
                  STT 语音识别
                </label>
              </div>
            </div>

            <Input
              label="月度封顶额度 (USD，0 = 不设月度封顶)"
              type="number"
              step="0.5"
              min="0"
              value={formLimit}
              onChange={setFormLimit}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono tabular",
              }}
            />

            <div className="pt-1">
              <Switch
                checked={formEnabled}
                onCheckedChange={setFormEnabled}
                label={formEnabled ? "加入路由调度池" : "暂时禁用（保留历史账本）"}
                sound={false}
                className="text-xs text-foreground"
              />
            </div>
          </div>

          <div className="px-5 py-3.5 border-t border-border flex items-center justify-end gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              sound={false}
              onClick={() => setDrawerOpen(false)}
              className="h-8 px-3 rounded-[8px] text-xs"
            >
              取消
            </Button>
            <StatefulButton
              type="submit"
              size="sm"
              state={saveChannelState}
              sound={false}
              loadingText="保存中…"
              successText="已保存"
              errorText="保存失败"
              className="h-8 px-4 rounded-[8px] text-xs"
            >
              {editingId !== null ? "保存修改" : "确认添加"}
            </StatefulButton>
          </div>
        </form>
      </Drawer>
    </div>
  );
}
